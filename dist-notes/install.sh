#!/bin/sh
# This script verifies the bundle checksums and copies Eva's programs into your personal bin folder, saving any replaced copies with a .previous suffix.
# It never uses sudo, never downloads anything, never starts or stops services, and never touches Eva's data folder or runs eva setup.
# Pass --dry-run to preview every step without making changes, or --uninstall to remove only the files this script installed.

set -eu

PROGRAMS="eva eva-d wb eva-evals"
MANIFEST_NAME=".eva-installed-files"
META_NAME=".eva-install-meta"
SCRIPT_DIR=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
# Only the bundle for macOS has the program that writes English speech down.
if [ -f "$SCRIPT_DIR/bin/eva-ears" ]; then
    PROGRAMS="$PROGRAMS eva-ears"
fi

BIN_DIR="${HOME:-}/.local/bin"
DRY_RUN=0
UNINSTALL=0
YES=0

usage() {
    cat <<'EOF'
Usage: ./install.sh [--bin-dir DIR] [--dry-run] [--uninstall] [--yes] [-h|--help]

Options:
  --bin-dir DIR   Install into DIR instead of ~/.local/bin.
  --dry-run       Print every step without changing any files.
  --uninstall     Remove only the files installed by this script.
  --yes           Skip the uninstall confirmation prompt.
  -h, --help      Show this help message.
EOF
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --bin-dir)
            if [ "$#" -lt 2 ] || [ -z "$2" ]; then
                printf 'Error: --bin-dir requires a folder path.\n' >&2
                exit 1
            fi
            BIN_DIR="$2"
            shift 2
            ;;
        --bin-dir=*)
            BIN_DIR="${1#--bin-dir=}"
            if [ -z "$BIN_DIR" ]; then
                printf 'Error: --bin-dir requires a folder path.\n' >&2
                exit 1
            fi
            shift
            ;;
        --dry-run)
            DRY_RUN=1
            shift
            ;;
        --uninstall)
            UNINSTALL=1
            shift
            ;;
        --yes)
            YES=1
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            printf 'Error: unknown option: %s\n' "$1" >&2
            usage >&2
            exit 1
            ;;
    esac
done

# Strip trailing slashes (except root '/') so PATH comparisons are consistent.
while [ "$BIN_DIR" != "/" ] && [ "${BIN_DIR%/}" != "$BIN_DIR" ]; do
    BIN_DIR="${BIN_DIR%/}"
done

if [ -z "$BIN_DIR" ]; then
    printf 'Error: could not determine install folder (HOME is unset and --bin-dir was not given).\n' >&2
    exit 1
fi

# EVA_INSTALL_TEST_UID is for automated tests only so they can simulate running as root.
CURRENT_UID="${EVA_INSTALL_TEST_UID:-$(id -u)}"
if [ "$CURRENT_UID" = "0" ]; then
    printf 'Error: do not run this installer as root.\n' >&2
    printf 'Eva installs per-user into your own home folder without elevated privileges.\n' >&2
    printf 'Re-run this script as your normal user account.\n' >&2
    exit 1
fi

MANIFEST_PATH="$BIN_DIR/$MANIFEST_NAME"
META_PATH="$BIN_DIR/$META_NAME"

# EVA_INSTALL_TEST_OS is for automated tests only so they can simulate macOS on other platforms.
CURRENT_OS="${EVA_INSTALL_TEST_OS:-$(uname -s)}"

normalize_path() {
    np_p="$1"
    while [ "$np_p" != "/" ] && [ "${np_p%/}" != "$np_p" ]; do
        np_p="${np_p%/}"
    done
    printf '%s' "$np_p"
}

canonical_dir() {
    cd_d=$(normalize_path "$1")
    if [ -d "$cd_d" ]; then
        (CDPATH='' cd -P -- "$cd_d" 2>/dev/null && pwd -P) || printf '%s' "$cd_d"
    else
        printf '%s' "$cd_d"
    fi
}

dirs_equal() {
    de_a=$(canonical_dir "$1")
    de_b=$(canonical_dir "$2")
    [ -n "$de_a" ] && [ "$de_a" = "$de_b" ]
}

append_line() {
    if [ -z "$1" ]; then
        printf '%s' "$2"
    else
        printf '%s\n%s' "$1" "$2"
    fi
}

dir_in_list() {
    dil_needle="$1"
    dil_haystack="$2"
    [ -z "$dil_needle" ] && return 1
    [ -z "$dil_haystack" ] && return 1
    dil_found=$(printf '%s\n' "$dil_haystack" | while IFS= read -r dil_item; do
        [ -z "$dil_item" ] && continue
        if dirs_equal "$dil_needle" "$dil_item"; then
            printf 'yes'
            break
        fi
    done)
    [ "$dil_found" = "yes" ]
}

parse_systemd_unit() {
    psu_file="$1"
    PARSED_EXEC=""
    PARSED_DATA_DIR=""
    if [ ! -r "$psu_file" ]; then
        return
    fi
    psu_parsed=$(awk -v home="${HOME:-}" '
        function ltrim(s) { sub(/^[ \t\r]+/, "", s); return s }
        function rtrim(s) { sub(/[ \t\r]+$/, "", s); return s }
        function trim(s)  { return rtrim(ltrim(s)) }
        function unescape(s) {
            gsub(/\\"/, "\"", s)
            gsub(/\\\\/, "\\", s)
            return s
        }
        function expand_home(s) {
            if (home != "" && substr(s, 1, 2) == "%h") {
                if (length(s) == 2 || substr(s, 3, 1) == "/") {
                    return home substr(s, 3)
                }
            }
            return s
        }
        {
            line = trim($0)
            if (line ~ /^ExecStart=/) {
                val = trim(substr(line, 11))
                while (val ~ /^[-@+!:]/) {
                    val = substr(val, 2)
                }
                if (substr(val, 1, 1) == "\"") {
                    out = ""
                    i = 2
                    n = length(val)
                    while (i <= n) {
                        c = substr(val, i, 1)
                        if (c == "\\" && i < n) {
                            out = out substr(val, i + 1, 1)
                            i += 2
                        } else if (c == "\"") {
                            break
                        } else {
                            out = out c
                            i++
                        }
                    }
                    exec_path = expand_home(out)
                } else {
                    sub(/[ \t].*$/, "", val)
                    exec_path = expand_home(unescape(val))
                }
            } else if (line ~ /^Environment=/) {
                val = trim(substr(line, 13))
                if (substr(val, 1, 1) == "\"" && substr(val, length(val), 1) == "\"" && length(val) >= 2) {
                    val = unescape(substr(val, 2, length(val) - 2))
                }
                if (val ~ /^EVA_HOME=/) {
                    data_dir = expand_home(substr(val, 10))
                } else if (match(val, /EVA_HOME="[^"]*"/)) {
                    seg = substr(val, RSTART + 10, RLENGTH - 11)
                    data_dir = expand_home(unescape(seg))
                } else if (match(val, /EVA_HOME=[^ \t"]+/)) {
                    seg = substr(val, RSTART + 9, RLENGTH - 9)
                    data_dir = expand_home(unescape(seg))
                }
            }
        }
        END {
            printf "%s\n%s\n.", exec_path, data_dir
        }
    ' "$psu_file")
    psu_nl='
'
    PARSED_EXEC="${psu_parsed%%"$psu_nl"*}"
    psu_rest="${psu_parsed#*"$psu_nl"}"
    PARSED_DATA_DIR="${psu_rest%%"$psu_nl"*}"
}

parse_launchd_plist() {
    plp_file="$1"
    PARSED_EXEC=""
    PARSED_DATA_DIR=""
    if [ ! -r "$plp_file" ]; then
        return
    fi
    plp_parsed=$(awk '
        function xml_unescape(s) {
            gsub(/&quot;/, "\"", s)
            gsub(/&apos;/, "\047", s)
            gsub(/&lt;/, "<", s)
            gsub(/&gt;/, ">", s)
            gsub(/&amp;/, "\\&", s)
            return s
        }
        function extract_string(s,    p1, rest, p2) {
            p1 = index(s, "<string>")
            if (p1 == 0) return ""
            rest = substr(s, p1 + 8)
            p2 = index(rest, "</string>")
            if (p2 == 0) return ""
            return xml_unescape(substr(rest, 1, p2 - 1))
        }
        {
            s = $0
            gsub(/></, ">\n<", s)
            n = split(s, parts, "\n")
            for (i = 1; i <= n; i++) {
                line = parts[i]
                gsub(/^[ \t\r]+|[ \t\r]+$/, "", line)
                if (line == "<key>ProgramArguments</key>") {
                    in_prog_args = 1
                    expect_prog = 0
                    expect_eva_home = 0
                    continue
                }
                if (line == "<key>Program</key>") {
                    expect_prog = 1
                    in_prog_args = 0
                    expect_eva_home = 0
                    continue
                }
                if (in_prog_args) {
                    if (line == "</array>") {
                        in_prog_args = 0
                    } else if (exec_path == "" && index(line, "<string>") > 0) {
                        exec_path = extract_string(line)
                        in_prog_args = 0
                    }
                    continue
                }
                if (expect_prog) {
                    if (exec_path == "" && index(line, "<string>") > 0) {
                        exec_path = extract_string(line)
                    }
                    expect_prog = 0
                    continue
                }
                if (line == "<key>EVA_HOME</key>") {
                    expect_eva_home = 1
                    continue
                }
                if (expect_eva_home) {
                    if (index(line, "<string>") > 0) {
                        data_dir = extract_string(line)
                    }
                    expect_eva_home = 0
                }
            }
        }
        END {
            printf "%s\n%s\n.", exec_path, data_dir
        }
    ' "$plp_file")
    plp_nl='
'
    PARSED_EXEC="${plp_parsed%%"$plp_nl"*}"
    plp_rest="${plp_parsed#*"$plp_nl"}"
    PARSED_DATA_DIR="${plp_rest%%"$plp_nl"*}"
}

scan_startup_units() {
    OWN_UNITS=""
    OWN_UNIT_DATA_DIRS=""
    OTHER_UNITS=""
    OTHER_UNIT_DATA_DIRS=""
    UNKNOWN_UNITS=""

    if [ -z "${HOME:-}" ]; then
        return
    fi

    ssu_default_data=$(normalize_path "$HOME/.eva-runtime")
    if [ "$CURRENT_OS" = "Darwin" ]; then
        for ssu_unit in "$HOME/Library/LaunchAgents/dev.eva.daemon.plist" "$HOME/Library/LaunchAgents"/dev.eva.daemon.*.plist; do
            if [ -e "$ssu_unit" ] || [ -L "$ssu_unit" ]; then
                parse_launchd_plist "$ssu_unit"
                if [ -n "$PARSED_EXEC" ]; then
                    ssu_exec_dir=$(dirname -- "$PARSED_EXEC")
                    if [ -n "$PARSED_DATA_DIR" ]; then
                        ssu_eff_data=$(normalize_path "$PARSED_DATA_DIR")
                    else
                        ssu_eff_data="$ssu_default_data"
                    fi
                    if dirs_equal "$ssu_exec_dir" "$BIN_DIR"; then
                        OWN_UNITS=$(append_line "$OWN_UNITS" "$ssu_unit")
                        OWN_UNIT_DATA_DIRS=$(append_line "$OWN_UNIT_DATA_DIRS" "$ssu_eff_data")
                    else
                        OTHER_UNITS=$(append_line "$OTHER_UNITS" "$ssu_unit")
                        OTHER_UNIT_DATA_DIRS=$(append_line "$OTHER_UNIT_DATA_DIRS" "$ssu_eff_data")
                    fi
                else
                    UNKNOWN_UNITS=$(append_line "$UNKNOWN_UNITS" "$ssu_unit")
                fi
            fi
        done
    else
        for ssu_unit in "$HOME/.config/systemd/user/eva-d.service" "$HOME/.config/systemd/user"/eva-d-*.service; do
            if [ -e "$ssu_unit" ] || [ -L "$ssu_unit" ]; then
                parse_systemd_unit "$ssu_unit"
                if [ -n "$PARSED_EXEC" ]; then
                    ssu_exec_dir=$(dirname -- "$PARSED_EXEC")
                    if [ -n "$PARSED_DATA_DIR" ]; then
                        ssu_eff_data=$(normalize_path "$PARSED_DATA_DIR")
                    else
                        ssu_eff_data="$ssu_default_data"
                    fi
                    if dirs_equal "$ssu_exec_dir" "$BIN_DIR"; then
                        OWN_UNITS=$(append_line "$OWN_UNITS" "$ssu_unit")
                        OWN_UNIT_DATA_DIRS=$(append_line "$OWN_UNIT_DATA_DIRS" "$ssu_eff_data")
                    else
                        OTHER_UNITS=$(append_line "$OTHER_UNITS" "$ssu_unit")
                        OTHER_UNIT_DATA_DIRS=$(append_line "$OTHER_UNIT_DATA_DIRS" "$ssu_eff_data")
                    fi
                else
                    UNKNOWN_UNITS=$(append_line "$UNKNOWN_UNITS" "$ssu_unit")
                fi
            fi
        done
    fi
}

parse_eva_toml_bind() {
    pet_file="$1"
    BIND_HOST=""
    BIND_PORT=""
    if [ ! -r "$pet_file" ]; then
        return
    fi
    pet_parsed=$(awk '
        function trim(s) { gsub(/^[ \t\r]+|[ \t\r]+$/, "", s); return s }
        {
            line = trim($0)
            if (line ~ /^#/ || line == "") next
            if (line ~ /^\[/) {
                in_server = (line ~ /^\[server\]([ \t]*(#.*)?)?$/) ? 1 : 0
                next
            }
            if (in_server && line ~ /^bind[ \t]*=/) {
                val = line
                sub(/^bind[ \t]*=[ \t]*/, "", val)
                sub(/[ \t]*#.*$/, "", val)
                val = trim(val)
                if ((substr(val, 1, 1) == "\"" && substr(val, length(val), 1) == "\"") ||
                    (substr(val, 1, 1) == "\047" && substr(val, length(val), 1) == "\047")) {
                    val = substr(val, 2, length(val) - 2)
                }
                bind_val = val
            }
        }
        END {
            if (bind_val == "") {
                printf "127.0.0.1\n4310\n."
            } else {
                # Split on last colon
                n = split(bind_val, parts, ":")
                if (n >= 2) {
                    port = parts[n]
                    host = substr(bind_val, 1, length(bind_val) - length(port) - 1)
                    gsub(/^\[|\]$/, "", host)
                    if (host == "" || host == "0.0.0.0") host = "127.0.0.1"
                    if (host == "::") host = "::1"
                    if (port ~ /^[0-9]+$/) {
                        printf "%s\n%s\n.", host, port
                    } else {
                        printf "\n\n."
                    }
                } else {
                    printf "\n\n."
                }
            }
        }
    ' "$pet_file")
    pet_nl='
'
    BIND_HOST="${pet_parsed%%"$pet_nl"*}"
    pet_rest="${pet_parsed#*"$pet_nl"}"
    BIND_PORT="${pet_rest%%"$pet_nl"*}"
}

is_port_listening() {
    ipl_host="$1"
    ipl_port="$2"
    case "$ipl_port" in
        ''|*[!0-9]*)
            return 1
            ;;
    esac
    if [ "$ipl_port" -lt 1 ] || [ "$ipl_port" -gt 65535 ]; then
        return 1
    fi

    if [ -r /proc/net/tcp ] || [ -r /proc/net/tcp6 ]; then
        ipl_hex=$(printf '%04X' "$ipl_port")
        for ipl_proc in /proc/net/tcp /proc/net/tcp6; do
            [ -r "$ipl_proc" ] || continue
            if awk -v hex="$ipl_hex" '
                NR > 1 && toupper($4) == "0A" {
                    n = split($2, a, ":")
                    if (n == 2 && toupper(a[2]) == hex) {
                        found = 1
                        exit 0
                    }
                }
                END { exit(found ? 0 : 1) }
            ' "$ipl_proc"; then
                return 0
            fi
        done
        return 1
    fi

    if command -v lsof >/dev/null 2>&1; then
        if lsof -nP -iTCP:"$ipl_port" -sTCP:LISTEN >/dev/null 2>&1; then
            return 0
        fi
        return 1
    fi

    if command -v ss >/dev/null 2>&1; then
        if ss -ltn "sport = :$ipl_port" 2>/dev/null | awk 'NR > 1 { found = 1; exit 0 } END { exit(found ? 0 : 1) }'; then
            return 0
        fi
        return 1
    fi

    if command -v nc >/dev/null 2>&1; then
        ipl_probe="${ipl_host:-127.0.0.1}"
        if nc -z "$ipl_probe" "$ipl_port" >/dev/null 2>&1; then
            return 0
        fi
    fi

    return 1
}

read_install_meta() {
    rim_file="$1"
    META_BIN_DIR=""
    META_DATA_DIR=""
    if [ ! -r "$rim_file" ]; then
        return
    fi
    while IFS= read -r rim_line || [ -n "$rim_line" ]; do
        case "$rim_line" in
            bin_dir=*)
                META_BIN_DIR=$(normalize_path "${rim_line#bin_dir=}")
                ;;
            data_dir=*)
                META_DATA_DIR=$(normalize_path "${rim_line#data_dir=}")
                ;;
        esac
    done < "$rim_file"
}

report_leftover_data_dir() {
    rld_dry="$1"
    if [ "$DATA_OWNER" = "own" ]; then
        if [ "$rld_dry" -eq 1 ]; then
            printf '[dry-run] Eva data folder would remain at %s.\n' "$DATA_DIR"
        else
            printf 'Eva data folder was left at %s.\n' "$DATA_DIR"
        fi
        if [ "$DATA_IN_USE" -eq 1 ]; then
            if [ -n "$OWN_UNITS" ]; then
                printf 'That folder is in use by a running Eva daemon (port %s). Stop it first with "eva service stop" before removing it.\n' "$DATA_PORT"
            else
                printf 'That folder is in use by a running Eva daemon (port %s). Stop eva-d first before removing it.\n' "$DATA_PORT"
            fi
        else
            printf 'To delete that folder by hand, run: rm -rf -- "%s"\n' "$DATA_DIR"
        fi
    elif [ "$DATA_OWNER" = "unknown" ]; then
        printf 'I can not tell whether %s belongs to this install.\n' "$DATA_DIR"
    elif [ "$DATA_OWNER" = "none" ] && [ -n "$DATA_DIR" ]; then
        printf 'No Eva data folder was found at %s.\n' "$DATA_DIR"
    fi
}

if [ "$UNINSTALL" -eq 1 ]; then
    EVA_HOME_EXPLICIT=0
    if [ -n "${EVA_HOME:-}" ]; then
        DATA_DIR=$(normalize_path "$EVA_HOME")
        EVA_HOME_EXPLICIT=1
    elif [ -n "${HOME:-}" ]; then
        DATA_DIR=$(normalize_path "$HOME/.eva-runtime")
    else
        DATA_DIR=""
    fi

    scan_startup_units
    read_install_meta "$META_PATH"

    DATA_OWNER="none"
    DATA_IN_USE=0
    DATA_PORT=""

    if [ -n "$DATA_DIR" ] && [ -d "$DATA_DIR" ]; then
        if [ -f "$DATA_DIR/eva.toml" ]; then
            parse_eva_toml_bind "$DATA_DIR/eva.toml"
            if [ -n "$BIND_PORT" ] && is_port_listening "$BIND_HOST" "$BIND_PORT"; then
                DATA_IN_USE=1
                DATA_PORT="$BIND_PORT"
            fi
        fi

        in_own_unit=0
        in_other_unit=0
        if dir_in_list "$DATA_DIR" "$OWN_UNIT_DATA_DIRS"; then
            in_own_unit=1
        fi
        if dir_in_list "$DATA_DIR" "$OTHER_UNIT_DATA_DIRS"; then
            in_other_unit=1
        fi

        if [ "$in_other_unit" -eq 1 ] && [ "$in_own_unit" -eq 1 ]; then
            DATA_OWNER="unknown"
        elif [ "$in_other_unit" -eq 1 ]; then
            DATA_OWNER="other"
        elif [ "$in_own_unit" -eq 1 ]; then
            DATA_OWNER="own"
        elif [ "$EVA_HOME_EXPLICIT" -eq 1 ]; then
            DATA_OWNER="own"
        elif [ -n "$META_DATA_DIR" ] && dirs_equal "$DATA_DIR" "$META_DATA_DIR"; then
            DATA_OWNER="own"
        elif [ -n "$UNKNOWN_UNITS" ]; then
            DATA_OWNER="unknown"
        elif [ -n "$META_BIN_DIR" ] && ! dirs_equal "$META_BIN_DIR" "$BIN_DIR"; then
            DATA_OWNER="unknown"
        else
            DATA_OWNER="own"
        fi
    fi

    if [ -n "$OTHER_UNITS" ]; then
        printf '%s\n' "$OTHER_UNITS" | while IFS= read -r u; do
            [ -z "$u" ] && continue
            printf 'Start-up unit %s belongs to another Eva on this computer and is left alone.\n' "$u"
        done
    fi
    if [ "$DATA_OWNER" = "other" ]; then
        printf 'Data folder %s belongs to another Eva on this computer and is left alone.\n' "$DATA_DIR"
    fi
    if [ -n "$UNKNOWN_UNITS" ]; then
        printf '%s\n' "$UNKNOWN_UNITS" | while IFS= read -r u; do
            [ -z "$u" ] && continue
            printf 'I can not tell whether start-up unit %s belongs to this install; it is left alone.\n' "$u"
        done
    fi

    if [ ! -f "$MANIFEST_PATH" ]; then
        printf 'No Eva install record found at %s; nothing removed.\n' "$MANIFEST_PATH"
        if [ "$DATA_OWNER" = "own" ]; then
            if [ "$DATA_IN_USE" -eq 1 ]; then
                printf 'Eva data folder at %s is in use by a running Eva daemon (port %s). Stop eva-d first before removing it.\n' "$DATA_DIR" "$DATA_PORT"
            else
                printf 'Eva data folder is at %s. To delete it by hand, run: rm -rf -- "%s"\n' "$DATA_DIR" "$DATA_DIR"
            fi
        elif [ "$DATA_OWNER" = "unknown" ]; then
            printf 'I can not tell whether %s belongs to this install.\n' "$DATA_DIR"
        fi
        exit 0
    fi

    HAS_OWN_DATA=0
    if [ "$DATA_OWNER" = "own" ]; then
        HAS_OWN_DATA=1
    fi
    HAS_OWN_UNIT=0
    if [ -n "$OWN_UNITS" ]; then
        HAS_OWN_UNIT=1
    fi

    if [ "$HAS_OWN_DATA" -eq 1 ] || [ "$HAS_OWN_UNIT" -eq 1 ]; then
        printf 'Found existing Eva files that this script does not remove:\n'
        if [ "$HAS_OWN_UNIT" -eq 1 ]; then
            printf '%s\n' "$OWN_UNITS" | while IFS= read -r u; do
                [ -z "$u" ] && continue
                printf '  start-up unit: %s\n' "$u"
            done
        fi
        if [ "$HAS_OWN_DATA" -eq 1 ]; then
            printf '  data folder:   %s\n' "$DATA_DIR"
        fi
        printf 'If you also want the start-up unit and data folder gone, run "eva setup remove" first while eva is still installed.\n'
        if [ "$DRY_RUN" -eq 1 ]; then
            if [ "$YES" -eq 1 ]; then
                printf '[dry-run] --yes given; would continue without asking.\n'
            else
                printf '[dry-run] Would ask whether to continue removing the installed programs (pass --yes to skip).\n'
            fi
        elif [ "$YES" -eq 1 ]; then
            printf 'Continuing (--yes given).\n'
        else
            IS_TTY=0
            if [ -n "${EVA_INSTALL_TEST_TTY:-}" ]; then
                if [ "$EVA_INSTALL_TEST_TTY" = "1" ]; then
                    IS_TTY=1
                fi
            elif [ -t 0 ]; then
                IS_TTY=1
            fi
            if [ "$IS_TTY" -ne 1 ]; then
                printf 'Error: cannot ask for confirmation without a terminal. Run "eva setup remove" first, or re-run with --yes to remove the programs anyway.\n' >&2
                exit 1
            fi
            printf 'Remove the installed Eva programs anyway? [y/N] '
            if ! IFS= read -r answer; then
                printf 'Cancelled; nothing removed.\n'
                exit 1
            fi
            case "$answer" in
                y|Y|yes|YES|Yes)
                    ;;
                *)
                    printf 'Cancelled; nothing removed.\n'
                    exit 1
                    ;;
            esac
        fi
    fi

    while IFS= read -r name || [ -n "$name" ]; do
        [ -z "$name" ] && continue
        case "$name" in
            */*|.|..)
                printf 'Error: refusing to remove unexpected entry "%s" from %s.\n' "$name" "$MANIFEST_PATH" >&2
                exit 1
                ;;
        esac
        target="$BIN_DIR/$name"
        if [ -e "$target" ] || [ -L "$target" ]; then
            if [ "$DRY_RUN" -eq 1 ]; then
                printf '[dry-run] Would remove %s\n' "$target"
            else
                rm -f -- "$target"
                printf 'Removed %s\n' "$target"
            fi
        fi
    done < "$MANIFEST_PATH"

    if [ "$DRY_RUN" -eq 1 ]; then
        printf '[dry-run] Would remove %s\n' "$MANIFEST_PATH"
    else
        rm -f -- "$MANIFEST_PATH"
        printf 'Removed %s\n' "$MANIFEST_PATH"
    fi

    if [ -e "$META_PATH" ] || [ -L "$META_PATH" ]; then
        if [ "$DRY_RUN" -eq 1 ]; then
            printf '[dry-run] Would remove %s\n' "$META_PATH"
        else
            rm -f -- "$META_PATH"
            printf 'Removed %s\n' "$META_PATH"
        fi
    fi

    printf 'Previous backups (*.previous) and other files were left untouched.\n'
    report_leftover_data_dir "$DRY_RUN"
    if [ "$HAS_OWN_UNIT" -eq 1 ]; then
        printf '%s\n' "$OWN_UNITS" | while IFS= read -r u; do
            [ -z "$u" ] && continue
            if [ "$DRY_RUN" -eq 1 ]; then
                printf '[dry-run] Start-up unit would remain at %s.\n' "$u"
            else
                printf 'Start-up unit was left at %s.\n' "$u"
            fi
        done
    fi
    exit 0
fi

compute_sha256() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | awk '{print $1}'
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$1" | awk '{print $1}'
    else
        printf 'Error: neither sha256sum nor shasum is available to verify checksums.\n' >&2
        exit 1
    fi
}

lookup_expected_sha256() {
    target_rel="$1"
    sums_file="$2"
    found=""
    while IFS= read -r line || [ -n "$line" ]; do
        [ -z "$line" ] && continue
        sum_val=$(printf '%s\n' "$line" | awk '{print $1}')
        file_val=$(printf '%s\n' "$line" | awk '{print $2}')
        file_val="${file_val#\*}"
        if [ "$file_val" = "$target_rel" ]; then
            found="$sum_val"
            break
        fi
    done < "$sums_file"
    printf '%s' "$found"
}

SUMS_FILE="$SCRIPT_DIR/SHA256SUMS"
if [ ! -f "$SUMS_FILE" ]; then
    printf 'Error: checksum file %s is missing.\n' "$SUMS_FILE" >&2
    exit 1
fi

verify_bundle_file() {
    rel="$1"
    full="$SCRIPT_DIR/$rel"
    if [ ! -f "$full" ]; then
        printf 'Error: expected bundle file %s is missing.\n' "$full" >&2
        exit 1
    fi
    expected=$(lookup_expected_sha256 "$rel" "$SUMS_FILE" | tr 'A-F' 'a-f')
    if [ -z "$expected" ]; then
        printf 'Error: %s is not listed in %s.\n' "$rel" "$SUMS_FILE" >&2
        exit 1
    fi
    actual=$(compute_sha256 "$full" | tr 'A-F' 'a-f')
    if [ "$actual" != "$expected" ]; then
        printf 'Error: checksum mismatch for %s (expected %s, got %s).\n' "$rel" "$expected" "$actual" >&2
        exit 1
    fi
}

printf 'Verifying bundle checksums from %s...\n' "$SUMS_FILE"
verify_bundle_file "install.sh"
# shellcheck disable=SC2086
for prog in $PROGRAMS; do
    verify_bundle_file "bin/$prog"
done
printf 'Checksums OK.\n'

if [ ! -d "$BIN_DIR" ]; then
    if [ "$DRY_RUN" -eq 1 ]; then
        printf '[dry-run] Would create folder %s\n' "$BIN_DIR"
    else
        mkdir -p -- "$BIN_DIR"
        printf 'Created folder %s\n' "$BIN_DIR"
    fi
fi

# shellcheck disable=SC2086
for prog in $PROGRAMS; do
    src="$SCRIPT_DIR/bin/$prog"
    dst="$BIN_DIR/$prog"
    backup="$BIN_DIR/$prog.previous"
    if [ -e "$dst" ] || [ -L "$dst" ]; then
        if [ "$DRY_RUN" -eq 1 ]; then
            printf '[dry-run] Would back up existing %s to %s\n' "$dst" "$backup"
        else
            mv -- "$dst" "$backup"
            printf 'Backed up existing %s to %s\n' "$dst" "$backup"
        fi
    fi
    if [ "$DRY_RUN" -eq 1 ]; then
        printf '[dry-run] Would install %s to %s\n' "$src" "$dst"
        if [ "$CURRENT_OS" = "Darwin" ]; then
            printf '[dry-run] Would clear macOS quarantine mark on %s (xattr -d com.apple.quarantine)\n' "$dst"
        fi
    else
        cp -- "$src" "$dst"
        chmod 755 "$dst"
        if [ "$CURRENT_OS" = "Darwin" ] && command -v xattr >/dev/null 2>&1; then
            xattr -d com.apple.quarantine "$dst" >/dev/null 2>&1 || true
        fi
        printf 'Installed %s\n' "$dst"
    fi
done

INSTALL_VERSION="unknown"
if [ -f "$SCRIPT_DIR/VERSION" ]; then
    ver_line=""
    IFS= read -r ver_line < "$SCRIPT_DIR/VERSION" || true
    ver_line=$(printf '%s' "$ver_line" | tr -d '\r')
    if [ -n "$ver_line" ]; then
        INSTALL_VERSION="$ver_line"
    fi
fi

if [ "$DRY_RUN" -eq 1 ]; then
    printf '[dry-run] Would write installed-files list to %s\n' "$MANIFEST_PATH"
    printf '[dry-run] Would write install details to %s\n' "$META_PATH"
else
    : > "$MANIFEST_PATH"
    # shellcheck disable=SC2086
    for prog in $PROGRAMS; do
        printf '%s\n' "$prog" >> "$MANIFEST_PATH"
    done
    printf 'Recorded installed files in %s\n' "$MANIFEST_PATH"

    if command -v date >/dev/null 2>&1; then
        INSTALL_DATE=$(date -u '+%Y-%m-%dT%H:%M:%SZ')
    else
        INSTALL_DATE="unknown"
    fi
    {
        printf 'bin_dir=%s\n' "$BIN_DIR"
        printf 'installed_at=%s\n' "$INSTALL_DATE"
        printf 'version=%s\n' "$INSTALL_VERSION"
    } > "$META_PATH"
    printf 'Recorded install details in %s\n' "$META_PATH"
fi

# Until the folder is on the PATH, only the whole path finds eva.
EVA_COMMAND=$BIN_DIR/eva
case ":${PATH:-}:" in
    *":$BIN_DIR:"*)
        EVA_COMMAND=eva
        printf '%s is already on your PATH.\n' "$BIN_DIR"
        ;;
    *)
        shell_name=$(basename -- "${SHELL:-sh}")
        case "$shell_name" in
            zsh)
                printf '%s is not on your PATH. Add this line to ~/.zshrc:\n' "$BIN_DIR"
                printf "  export PATH=\"%s:\$PATH\"\n" "$BIN_DIR"
                ;;
            bash)
                printf '%s is not on your PATH. Add this line to ~/.bashrc:\n' "$BIN_DIR"
                printf "  export PATH=\"%s:\$PATH\"\n" "$BIN_DIR"
                ;;
            fish)
                printf '%s is not on your PATH. Add this line to ~/.config/fish/config.fish:\n' "$BIN_DIR"
                printf "  set -gx PATH \"%s\" \$PATH\n" "$BIN_DIR"
                ;;
            *)
                printf '%s is not on your PATH. Add this line to ~/.profile:\n' "$BIN_DIR"
                printf "  export PATH=\"%s:\$PATH\"\n" "$BIN_DIR"
                ;;
        esac
        ;;
esac

# This bundle has the agent for the terminal too, so a copy that was installed alone is not needed.
AGENT_ALONE="${HOME:-}/.local/share/eva-agent"
if [ -f "$AGENT_ALONE/eva" ] && [ -f "$AGENT_ALONE/uninstall.sh" ]; then
    printf 'The agent alone is also installed in %s. This bundle has it already. Remove that copy with: sh "%s/uninstall.sh"\n' "$AGENT_ALONE" "$AGENT_ALONE"
fi

scan_startup_units
if [ "$DRY_RUN" -eq 1 ]; then
    printf '[dry-run] No files were changed. After a real install, run: %s setup\n' "$EVA_COMMAND"
else
    printf 'Done. Next, run: %s setup\n' "$EVA_COMMAND"
fi
if [ -n "$OTHER_UNITS" ]; then
    printf 'Another Eva start-up unit already exists on this computer; run "eva setup --no-autostart" to keep the other one'\''s start-up unit as it is (see "Installing beside another Eva" in README.txt).\n'
fi
