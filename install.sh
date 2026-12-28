#!/usr/bin/env bash
# Installs, updates or removes anr_bin on x86_64 Linux. It builds nothing: it takes the finished packages of a
# release, checks their SHA-256, and hands them to the package manager of the system. Where there is no package for
# the system, or the system is read-only, the app goes into the home directory and root is not needed.
#
#   bash install.sh [--from FOLDER] [--version X.Y.Z] [--user] [--yes] [--force]
#   bash install.sh --uninstall [--yes]
if [ -z "${BASH_VERSION:-}" ]; then
    echo "Run this script with bash: bash install.sh" >&2
    exit 1
fi
set -Eeuo pipefail

readonly REPO=https://github.com/haidrsalam1/anr_bin
readonly ID=io.github.anr_manager.AnrManager
work=
ROOT=()

say() { printf '%s\n' "$*"; }
step() { printf '==> %s\n' "$*"; }
die() { printf 'Error: %s\n' "$*" >&2; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }

on_error() {
    local status=$1 line=$2
    printf 'Error: the installation stopped at line %s (status %s). See the message above.\n' "$line" "$status" >&2
    exit "$status"
}
trap 'on_error $? $LINENO' ERR
trap '[ -z "$work" ] || rm -rf -- "$work"' EXIT

usage() {
    cat <<'TEXT'
Installs anr_bin, or updates it if it is installed.

  bash install.sh                 install or update
  bash install.sh --uninstall     remove the app; settings and recovery points stay

  --from FOLDER     use the release files in this folder instead of downloading them
  --version X.Y.Z   install this version, not the latest; also allows an older one than installed
  --user            install into the home directory, without root and without the package manager
  --yes             do not ask
  --force           install again although this version is installed
TEXT
}

# ---------------------------------------------------------------- options

action=install from='' wanted='' user=0 yes=0 force=0
while [ $# -gt 0 ]; do
    case $1 in
    --from) [ $# -ge 2 ] || die "--from needs a folder"; from=$2; shift ;;
    --version) [ $# -ge 2 ] || die "--version needs a version"; wanted=${2#v}; shift ;;
    --uninstall) action=uninstall ;;
    --user) user=1 ;;
    --yes | -y) yes=1 ;;
    --force) force=1 ;;
    --help | -h) usage; exit 0 ;;
    *) usage >&2; die "unknown option: $1" ;;
    esac
    shift
done
[[ -z $wanted || $wanted =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "not a version: $wanted"
if [ -n "$from" ]; then
    [ -d "$from" ] || die "there is no folder $from"
    from=$(cd -- "$from" && pwd)
fi

confirm() {
    [ "$yes" = 0 ] || return 0
    if ! { : < /dev/tty; } 2>/dev/null; then die "there is no terminal to ask on. Add --yes to agree in advance"; fi
    local answer
    read -r -p "$1 [y/N] " answer < /dev/tty
    [[ $answer == [yY]* ]] || die "stopped; nothing was changed"
}

# ---------------------------------------------------------------- the system

[ "$(uname -s)" = Linux ] || die "this installer is for Linux"
[ "$(uname -m)" = x86_64 ] || die "anr_bin is only built for x86_64, this computer is $(uname -m)"

# Read as data: the file is not run.
os_field() { sed -n "s/^$1=//p" /etc/os-release 2>/dev/null | tr -d "\"'" | head -n 1; }
os=$(os_field PRETTY_NAME)
os=${os:-unknown Linux}

manager=none
for name in pacman apt-get dnf zypper apk xbps-install emerge; do
    if have "$name"; then manager=$name; break; fi
done

# Whether /usr belongs to an image that a package manager must not change (SteamOS, Silverblue, Bazzite, MicroOS).
read_only_system() {
    [ -e /run/ostree-booted ] && return 0
    [ "$(os_field ID)" = steamos ] && return 0
    awk '($2 == "/" || $2 == "/usr") { opts = $4 } END { exit !(("," opts ",") ~ /,ro,/) }' /proc/mounts
}

method=$manager
case $manager in
pacman | apt-get | dnf | zypper) ;;
*) method=user ;;
esac
if [ "$user" = 1 ] || read_only_system; then method=user; fi

need_root() {
    [ "$(id -u)" != 0 ] || return 0
    if have sudo; then ROOT=(sudo); elif have doas; then ROOT=(doas); else
        die "neither sudo nor doas is installed. Run this script as root, or add --user"
    fi
}
as_root() { ${ROOT[@]+"${ROOT[@]}"} "$@"; }

# ---------------------------------------------------------------- what is installed

home_paths() {
    [ -n "${HOME:-}" ] && [ -d "$HOME" ] || die "the home directory is not known"
    app_dir=$HOME/.local/lib/anr_bin
    link=$HOME/.local/bin/anr_bin
    data=${XDG_DATA_HOME:-$HOME/.local/share}
    entry=$data/applications/$ID.desktop
    icon=$data/icons/hicolor/scalable/apps/$ID.svg
}

# Only a folder that this script made is ever replaced or removed.
own_folder() { [ -f "$app_dir/.anr_bin-version" ]; }

user_version() { if own_folder; then cat -- "$app_dir/.anr_bin-version"; fi; }

system_version() {
    case $manager in
    pacman) pacman -Q anr_bin 2>/dev/null | awk '{ print $2 }' ;;
    apt-get) dpkg-query -W -f '${db:Status-Abbrev} ${Version}\n' anr-bin 2>/dev/null | awk '$1 == "ii" { print $2 }' ;;
    dnf | zypper) if rpm -q anr_bin >/dev/null 2>&1; then rpm -q --qf '%{VERSION}\n' anr_bin; fi ;;
    esac | sed 's/-[0-9.]*$//' || true
}

not_running() {
    local pid
    for pid in /proc/[0-9]*; do
        if [ "$(cat "$pid/comm" 2>/dev/null)" = anr_bin ] && [ -O "$pid" ]; then
            die "anr_bin is open. Close it and run this script again"
        fi
    done
}

remove_user() {
    own_folder || die "$app_dir was not made by this script and is left alone"
    if [ -L "$link" ] && [ "$(readlink -- "$link")" = "$app_dir/AppRun" ]; then rm -f -- "$link"; fi
    if [ -f "$entry" ] && grep -qF "$app_dir" "$entry"; then rm -f -- "$entry" "$icon"; fi
    rm -rf -- "$app_dir"
}

remove_system() {
    need_root
    case $manager in
    pacman) as_root pacman -R --noconfirm anr_bin ;;
    apt-get) as_root apt-get remove -y anr-bin ;;
    dnf) as_root dnf remove -y anr_bin ;;
    zypper) as_root zypper --non-interactive remove anr_bin ;;
    esac
}

# ---------------------------------------------------------------- remove

if [ "$action" = uninstall ]; then
    home_paths
    in_home=$(user_version) in_system=$(system_version)
    [ -n "$in_home$in_system" ] || { say "anr_bin is not installed."; exit 0; }
    not_running
    say "This removes the app. ANR stays in the games where it is installed: remove it there first, in the app."
    confirm "Remove anr_bin ${in_system:-$in_home}?"
    [ -z "$in_home" ] || remove_user
    [ -z "$in_system" ] || remove_system
    step "Removed"
    say "Settings and recovery points are still in ${XDG_CONFIG_HOME:-$HOME/.config}/anr-manager and $data/anr-manager."
    exit 0
fi

# ---------------------------------------------------------------- get the files

if [ "$method" = user ]; then
    [ "$(id -u)" != 0 ] || die "without a package for this system the app is installed for one user. Run this script as that user, not as root"
    home_paths
    [ ! -e "$app_dir" ] || own_folder || die "$app_dir exists and was not made by this script"
    [ ! -e "$link" ] && [ ! -L "$link" ] || [ "$(readlink -- "$link" || true)" = "$app_dir/AppRun" ] ||
        die "$link exists and was not made by this script"
    installed=$(user_version)
else
    installed=$(system_version)
fi

for tool in sha256sum sed awk grep mktemp; do have "$tool" || die "the program $tool is missing"; done
work=$(mktemp -d "${TMPDIR:-/tmp}/anr_bin-install.XXXXXX")

# fetch ADDRESS FILE: over https only, also after a redirect.
fetch() {
    if have curl; then
        curl -fL --proto '=https' --proto-redir '=https' --retry 3 --connect-timeout 20 -sS -o "$2" "$1"
    elif have wget; then
        wget -q --https-only --tries=3 --timeout=20 -O "$2" "$1"
    else
        die "curl or wget is needed to download. Install one of them, or download the files yourself and use --from"
    fi || die "the download failed: $1"
}

if [ -z "$from" ]; then
    if [ -n "$wanted" ]; then base=$REPO/releases/download/v$wanted; else base=$REPO/releases/latest/download; fi
    step "Reading the list of files from $REPO"
    fetch "$base/SHA256SUMS" "$work/SHA256SUMS"
    sums=$work/SHA256SUMS
else
    sums=$from/SHA256SUMS
    [ -f "$sums" ] || die "$from has no SHA256SUMS"
fi

v='[0-9]+\.[0-9]+\.[0-9]+'
case $method in
pacman) pattern="anr_bin-$v-[0-9]+-x86_64\.pkg\.tar\.zst" ;;
apt-get) pattern="anr-bin_$v-[0-9]+_amd64\.deb" ;;
dnf | zypper) pattern="anr_bin-$v-[0-9]+\.x86_64\.rpm" ;;
user) pattern="anr_bin-$v-x86_64\.AppImage" ;;
esac
[ -z "$wanted" ] || pattern=${pattern//"$v"/${wanted//./\\.}}
lines=$(grep -xE "[0-9a-f]{64} [ *]$pattern" "$sums" || true)
[ -n "$lines" ] || die "the release has no file for this system ($method${wanted:+, version $wanted})"
[ "$(wc -l <<< "$lines")" = 1 ] || die "there is more than one version in $sums. Choose one with --version"
sum=${lines%% *}
file=${lines##*[ *]}
version=$(grep -oE "$v" <<< "$file" | head -n 1)

say "System:    $os"
say "Method:    $([ "$method" = user ] && echo "home directory, without root" || echo "package for $method")"
say "Installed: ${installed:-no}"
say "Available: $version"

if [ -n "$installed" ]; then
    newest=$(printf '%s\n' "$installed" "$version" | sort -V | tail -n 1)
    if [ "$installed" = "$version" ] && [ "$force" = 0 ]; then
        say "This version is already installed. Nothing to do."
        exit 0
    elif [ "$newest" != "$version" ] && [ -z "$wanted" ]; then
        die "the installed version is newer. Add --version $version to go back to the older one"
    fi
    not_running
fi
confirm "Continue?"

if [ -n "$from" ]; then
    [ -f "$from/$file" ] || die "$from/$file is missing"
    cp -- "$from/$file" "$work/$file"
else
    step "Downloading $file"
    fetch "$REPO/releases/download/v$version/$file" "$work/$file"
fi
actual=$(sha256sum < "$work/$file")
[ "${actual%% *}" = "$sum" ] || die "the checksum of $file is wrong. It was not installed"
step "Checksum is correct"

# ---------------------------------------------------------------- install

# The app needs these two from the system; its packages name them, the home directory has no such mechanism.
user_dependencies() {
    local missing=()
    [ -e /etc/ssl/certs/ca-certificates.crt ] || [ -e /etc/pki/tls/certs/ca-bundle.crt ] || [ -e /etc/ssl/cert.pem ] ||
        [ -e /etc/ssl/ca-bundle.pem ] || missing+=(ca-certificates)
    [ -e /etc/fonts/fonts.conf ] || missing+=(fontconfig)
    if [ ${#missing[@]} = 0 ]; then return 0; fi
    local command=()
    case $manager in
    apk) command=(apk add) ;;
    xbps-install) command=(xbps-install -y) ;;
    apt-get) command=(apt-get install -y) ;;
    dnf) command=(dnf install -y) ;;
    zypper) command=(zypper --non-interactive install) ;;
    pacman) command=(pacman -S --needed --noconfirm) ;;
    emerge)
        command=(emerge --noreplace)
        missing=("${missing[@]/#ca-certificates/app-misc/ca-certificates}")
        missing=("${missing[@]/#fontconfig/media-libs/fontconfig}")
        ;;
    esac
    if [ ${#command[@]} = 0 ] || read_only_system; then
        say "Warning: missing on this system, the app needs it: ${missing[*]}"
        return 0
    fi
    have sudo || have doas || die "the app needs ${missing[*]}. Install it as root (${command[*]} ${missing[*]}), then run this script again"
    confirm "The app needs ${missing[*]}. Install it now?"
    need_root
    as_root "${command[@]}" "${missing[@]}"
}

install_user() {
    user_dependencies
    step "Installing into $app_dir"
    chmod 755 "$work/$file"
    # Unpacked, the app starts faster and does not need FUSE.
    (cd "$work" && "./$file" --appimage-extract > /dev/null)
    local new=$work/squashfs-root
    [ -x "$new/AppRun" ] && [ -x "$new/usr/bin/anr_bin" ] || die "$file does not have the expected content"
    [ "$("$new/AppRun" --version)" = "anr_bin $version" ] || die "the new version does not run on this system"
    echo "$version" > "$new/.anr_bin-version"
    mkdir -p -- "$(dirname "$app_dir")" "$(dirname "$link")" "$(dirname "$entry")" "$(dirname "$icon")"
    # First to the same disk, then two renames: a full disk leaves the old version as it is.
    local staged=$app_dir.new.$$ old=$app_dir.old.$$
    cp -a -- "$new" "$staged" || { rm -rf -- "$staged"; die "cannot write to $(dirname "$app_dir")"; }
    if [ -e "$app_dir" ]; then mv -- "$app_dir" "$old"; fi
    if ! mv -- "$staged" "$app_dir"; then
        if [ -e "$old" ]; then mv -- "$old" "$app_dir"; fi
        die "cannot write to $app_dir; the previous version was put back"
    fi
    rm -rf -- "$old"
    ln -sfn -- "$app_dir/AppRun" "$link"
    cp -- "$app_dir/usr/share/icons/hicolor/scalable/apps/$ID.svg" "$icon"
    # Quoted as the specification of desktop entries asks for: spaces are allowed in the path.
    local quoted=${app_dir//\\/\\\\\\\\} rest
    quoted=${quoted//\"/\\\\\"} quoted=${quoted//\`/\\\\\`} quoted=${quoted//\$/\\\\\$} quoted=${quoted//%/%%}
    rest=$(grep -v '^Exec=' "$app_dir/$ID.desktop")
    { printf '%s\n' "$rest"; printf 'Exec="%s/AppRun"\n' "$quoted"; } > "$entry"
}

case $method in
user) install_user ;;
*)
    need_root
    chmod 755 "$work"
    chmod 644 "$work/$file"
    step "Installing with $method"
    case $method in
    pacman) as_root pacman -U --noconfirm "$work/$file" ;;
    apt-get)
        # A new container or an old system may not know any package yet.
        [ -n "$(find /var/lib/apt/lists -name '*Packages*' -print -quit 2>/dev/null)" ] || as_root apt-get update
        as_root apt-get install -y --allow-downgrades --reinstall "$work/$file"
        ;;
    # Our packages are not signed, the checksum above stands in for that. Signatures of all others are still checked.
    dnf)
        verb=install
        if [ "$installed" = "$version" ]; then verb=reinstall; elif [ -n "$installed" ] && [ "$newest" != "$version" ]; then verb=downgrade; fi
        as_root dnf "$verb" -y --setopt=localpkg_gpgcheck=0 "$work/$file"
        ;;
    zypper) as_root zypper --non-interactive install --allow-unsigned-rpm --oldpackage --force "$work/$file" ;;
    esac
    # A copy in the home directory would be found first and hide the new version.
    if [ -n "${HOME:-}" ] && [ -d "$HOME" ]; then
        home_paths
        if own_folder; then step "Removing the older copy in $app_dir"; remove_user; fi
    fi
    ;;
esac

step "Checking the result"
case $method in user) program=$link ;; *) program=/usr/bin/anr_bin ;; esac
found=$("$program" --version) || die "$program does not start"
[ "$found" = "anr_bin $version" ] || die "$program reports \"$found\" instead of version $version"
if have update-desktop-database && [ "$method" = user ]; then update-desktop-database -q "$data/applications" || true; fi
say "anr_bin $version is installed. Start it from the application menu or with: anr_bin"
if [ "$method" = user ] && [[ ":$PATH:" != *":$HOME/.local/bin:"* ]]; then
    say "In a terminal use the full path, because ~/.local/bin is not in PATH: $program"
fi
