#!/usr/bin/env bash
set -euo pipefail
export LC_ALL=C

usage() {
    cat <<'HELP'
Usage: install.sh [--version TAG] [--dry-run] [--help]
Installs Kiana from the latest release or the requested tag.
KIANA_INSTALL_ROOT sets the install directory (default ~/.kiana).
KIANA_INSTALL_BASE_URL sets the asset directory (https:// or file://).
HELP
}

die() {
    printf 'install.sh: %s\n' "$*" >&2
    exit 1
}

version_pattern='^v?(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?(\+[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?$'
tag=''
dry_run=false
while (( $# )); do
    case "$1" in
        --version)
            (( $# >= 2 )) || die '--version requires a tag'
            [[ $2 =~ $version_pattern ]] || die "invalid version: $2"
            tag=$2
            shift 2
            ;;
        --dry-run) dry_run=true; shift ;;
        --help|-h) usage; exit 0 ;;
        *) die "unknown argument: $1" ;;
    esac
done

os=$(uname -s)
arch=$(uname -m)
case "$os:$arch" in
    Linux:x86_64|Linux:amd64) platform=linux-x64; workflow_platform=linux-x86_64 ;;
    Linux:aarch64|Linux:arm64) platform=linux-arm64; workflow_platform=linux-aarch64 ;;
    Darwin:x86_64|Darwin:amd64) platform=darwin-x64; workflow_platform=macos-x86_64 ;;
    Darwin:arm64|Darwin:aarch64) platform=darwin-arm64; workflow_platform=macos-aarch64 ;;
    *) die "unsupported platform: $os $arch" ;;
esac

root=${KIANA_INSTALL_ROOT:-"${HOME:?set HOME or KIANA_INSTALL_ROOT}/.kiana"}
case "$root" in
    /*) ;;
    *) root=$PWD/$root ;;
esac
base=${KIANA_INSTALL_BASE_URL:-}
if [[ -z $base ]]; then
    base=https://github.com/shirosoralumie648/kiana/releases
    if [[ -n $tag ]]; then
        base=$base/download/v${tag#v}
    else
        base=$base/latest/download
    fi
fi
base=${base%/}
case "$base" in
    https://?*|file:///*) ;;
    *) die 'KIANA_INSTALL_BASE_URL must be an HTTPS URL or an absolute file:// URL' ;;
esac
if $dry_run; then
    printf 'Would install Kiana %s (%s) from %s into %s\n' "${tag:-latest}" "$platform" "$base" "$root"
    exit 0
fi

download() {
    local name=$1 destination=$2 local_path
    if [[ $base == file://* ]]; then
        local_path=${base#file://}/$name
        if [[ -f $local_path ]]; then
            cp -- "$local_path" "$destination"
        else
            curl --fail --silent --show-error --globoff --proto '=file' --output "$destination" "$base/$name"
        fi
    else
        curl --fail --silent --show-error --location --globoff \
            --proto '=https' --proto-redir '=https' --output "$destination" "$base/$name"
    fi
}

scratch=$(mktemp -d "${TMPDIR:-/tmp}/kiana-install.XXXXXXXX")
stage=''
switch_dir=''
new_release=''
new_bin=false
activated=false
lock_dir=''
target=''
cleanup() {
    local status=$?
    trap - EXIT
    set +e
    # If interrupted just after the rename, the published link owns the release.
    if ! $activated && [[ -n $target && $(readlink "$root/current" 2>/dev/null) != "$target" ]]; then
        if $new_bin; then rm -f -- "$root/bin/kiana"; fi
        if [[ -n $new_release ]]; then rm -rf -- "$new_release"; fi
    fi
    if [[ -n $switch_dir ]]; then rm -rf -- "$switch_dir"; fi
    if [[ -n $stage ]]; then rm -rf -- "$stage"; fi
    if [[ -n $lock_dir ]]; then rmdir -- "$lock_dir"; fi
    rm -rf -- "$scratch"
    exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

download SHA256SUMS "$scratch/SHA256SUMS" || die 'could not download SHA256SUMS'
sum_pattern='^([[:xdigit:]]{64})[[:blank:]]+\*?([A-Za-z0-9._+-]+)$'
archive=''
expected=''
asset_tag=''
rank=0
seen=$'\n'
while IFS= read -r line || [[ -n $line ]]; do
    line=${line%$'\r'}
    [[ $line =~ $sum_pattern ]] || die 'malformed SHA256SUMS'
    digest=${BASH_REMATCH[1]}
    name=${BASH_REMATCH[2]}
    [[ $seen != *$'\n'"$name"$'\n'* ]] || die "duplicate checksum for $name"
    seen+="$name"$'\n'
    case "$name" in
        kiana-*-"$platform".tar.gz) suffix=-$platform.tar.gz; priority=2 ;;
        kiana-*-"$workflow_platform".tar.gz) suffix=-$workflow_platform.tar.gz; priority=1 ;;
        *) continue ;;
    esac
    candidate=${name#kiana-}
    candidate=${candidate%"$suffix"}
    [[ $candidate =~ $version_pattern ]] || die "invalid release tag in SHA256SUMS: $candidate"
    if [[ -n $tag && ${tag#v} != "${candidate#v}" ]]; then continue; fi
    [[ -z $asset_tag || ${asset_tag#v} == "${candidate#v}" ]] || die 'multiple release versions in SHA256SUMS'
    if [[ $candidate == "$tag" ]]; then priority=$((priority + 2)); fi
    if (( priority > rank )); then
        rank=$priority
        archive=$name
        expected=$(printf '%s' "$digest" | tr 'A-F' 'a-f')
        asset_tag=$candidate
    fi
done < "$scratch/SHA256SUMS"
[[ -n $archive ]] || die "no archive for ${tag:-latest} ($platform) in SHA256SUMS"

download "$archive" "$scratch/$archive" || die "could not download $archive"
if command -v sha256sum >/dev/null 2>&1; then
    actual=$(sha256sum < "$scratch/$archive")
elif command -v shasum >/dev/null 2>&1; then
    actual=$(shasum -a 256 < "$scratch/$archive")
else
    die 'sha256sum or shasum is required'
fi
actual=${actual%% *}
[[ $actual == "$expected" ]] || die "SHA256 mismatch for $archive (expected $expected, got $actual)"

# The release archives contain only files and directories with simple names.
tar -tzf "$scratch/$archive" > "$scratch/entries" || die "invalid archive: $archive"
tar -tvzf "$scratch/$archive" > "$scratch/types" || die "invalid archive: $archive"
while IFS= read -r line; do
    case "$line" in
        d*|-*) ;;
        *) die "unsupported member type in $archive" ;;
    esac
done < "$scratch/types"
while IFS= read -r entry; do
    entry=${entry#./}
    [[ -z $entry ]] && continue
    [[ $entry =~ ^[A-Za-z0-9._+/-]+$ && $entry != /* && /$entry/ != */../* ]] ||
        die "unsafe archive member: $entry"
done < "$scratch/entries"
mkdir "$scratch/unpacked"
tar -xzf "$scratch/$archive" -C "$scratch/unpacked"
payload=$scratch/unpacked
if [[ -d $payload/${archive%.tar.gz} ]]; then payload=$payload/${archive%.tar.gz}; fi
[[ -f $payload/kiana && -x $payload/kiana ]] || die "$archive does not contain an executable kiana"

mkdir -p -- "$root"
if command -v flock >/dev/null 2>&1; then
    exec 9>>"$root/install.lock"
    flock -n 9 || die "another installation is in progress at $root"
else
    mkdir -- "$root/install.lock.d" || die "could not lock installation at $root"
    lock_dir=$root/install.lock.d
fi
for directory in "$root/releases" "$root/bin"; do
    [[ ! -L $directory ]] || die "expected a directory: $directory"
    mkdir -p -- "$directory"
done

version=${asset_tag#v}
target=releases/$version
release=$root/$target
[[ ! -e $root/current || -L $root/current ]] || die "expected a symlink: $root/current"
if [[ -e $root/bin/kiana || -L $root/bin/kiana ]]; then
    [[ -L $root/bin/kiana && $(readlink "$root/bin/kiana") == ../current/bin/kiana ]] ||
        die "already exists: $root/bin/kiana"
fi

stage=$(mktemp -d "$root/releases/.install.XXXXXXXX")
if [[ -e $release || -L $release ]]; then
    [[ ! -L $release && -f $release/bin/kiana && -x $release/bin/kiana && -f $release/.archive-sha256 ]] &&
        [[ $(cat "$release/.archive-sha256") == "$expected" ]] ||
        die "existing release differs from $archive: $release"
else
    mkdir -p "$stage/release/bin"
    chmod 755 "$stage/release" "$stage/release/bin"
    cp -p -- "$payload/kiana" "$stage/release/bin/kiana"
    if [[ -f $payload/kiana-rpc ]]; then cp -p -- "$payload/kiana-rpc" "$stage/release/bin/"; fi
    if [[ -f $payload/CHANGELOG.md ]]; then cp -- "$payload/CHANGELOG.md" "$stage/release/bin/"; fi
    printf '%s\n' "$expected" > "$stage/release/.archive-sha256"
    new_release=$release
    mv -- "$stage/release" "$release"
fi

# The bin symlink is stable across upgrades, so one rename activates the release.
if [[ ! -L $root/bin/kiana ]]; then
    new_bin=true
    ln -s ../current/bin/kiana "$root/bin/kiana"
fi
if [[ $(readlink "$root/current" 2>/dev/null || :) != "$target" ]]; then
    switch_dir=$(mktemp -d "$root/.activate.XXXXXXXX")
    ln -s "$target" "$switch_dir/current"
    if [[ $os == Darwin ]]; then
        mv -fh -- "$switch_dir/current" "$root/current"
    else
        mv -Tf -- "$switch_dir/current" "$root/current"
    fi
fi
activated=true
printf 'Installed Kiana %s at %s/bin/kiana\n' "$version" "$root"
