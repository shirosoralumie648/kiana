#!/usr/bin/env bash
set -euo pipefail
export LC_ALL=C

usage() {
    cat <<'HELP'
Usage: install.sh [--version TAG] [--dry-run] [--help]
       install.sh --uninstall [--dry-run]
Installs kiana, kiana-rpc, kiana-host and the bundled kiana-codex client when included.
KIANA_INSTALL_ROOT sets the install directory (default ~/.kiana).
KIANA_INSTALL_BASE_URL sets the asset directory (https:// or file://).
KIANA_RELEASE_PUBLIC_KEY verifies the signed release manifest with a 64-character
hex Ed25519 public key (requires Python 3 and OpenSSL 3, cryptography or PyNaCl).
HELP
}

die() {
    printf 'install.sh: %s\n' "$*" >&2
    exit 1
}

version_pattern='^v?(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?(\+[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?$'
tag=''
dry_run=false
uninstall=false
while (( $# )); do
    case "$1" in
        --version)
            (( $# >= 2 )) || die '--version requires a tag'
            [[ $2 =~ $version_pattern ]] || die "invalid version: $2"
            tag=$2
            shift 2
            ;;
        --dry-run) dry_run=true; shift ;;
        --uninstall) uninstall=true; shift ;;
        --help|-h) usage; exit 0 ;;
        *) die "unknown argument: $1" ;;
    esac
done

root=${KIANA_INSTALL_ROOT:-"${HOME:?set HOME or KIANA_INSTALL_ROOT}/.kiana"}
case "$root" in
    /*) ;;
    *) root=$PWD/$root ;;
esac
managed_binaries=(kiana kiana-rpc kiana-host kiana-codex)
codex_metadata=(CODEX-LICENSE CODEX-NOTICE CODEX-REVISION)
scratch=''
stage=''
switch_dir=''
new_release=''
new_bins=()
activated=false
lock_dir=''
target=''
cleanup() {
    local status=$? binary
    trap - EXIT
    set +e
    # If interrupted just after the rename, the published link owns the release.
    if ! $activated && [[ -n $target && $(readlink "$root/current" 2>/dev/null) != "$target" ]]; then
        for binary in ${new_bins[@]+"${new_bins[@]}"}; do
            rm -f -- "$root/bin/$binary"
        done
        if [[ -n $new_release ]]; then rm -rf -- "$new_release"; fi
    fi
    if [[ -n $switch_dir ]]; then rm -rf -- "$switch_dir"; fi
    if [[ -n $stage ]]; then rm -rf -- "$stage"; fi
    if [[ -n $lock_dir ]]; then rmdir -- "$lock_dir"; fi
    if [[ -n $scratch ]]; then rm -rf -- "$scratch"; fi
    exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

lock_installation() {
    mkdir -p -- "$root"
    [[ ! -d $root/install.lock.d ]] || die "another installation is in progress at $root"
    if command -v flock >/dev/null 2>&1; then
        exec 9>>"$root/install.lock"
        flock -n 9 || die "could not acquire installation lock at $root"
    elif command -v python3 >/dev/null 2>&1; then
        exec 9>>"$root/install.lock"
        # The parent shell keeps the same open file description after Python exits.
        python3 -c 'import fcntl; fcntl.flock(9, fcntl.LOCK_EX | fcntl.LOCK_NB)' ||
            die "could not acquire installation lock at $root"
    else
        mkdir -- "$root/install.lock.d" || die "could not acquire installation lock at $root"
        lock_dir=$root/install.lock.d
    fi
}

if $uninstall; then
    [[ -z $tag ]] || die '--uninstall cannot be combined with --version'
    if $dry_run; then
        printf 'Would uninstall Kiana from %s\n' "$root"
        exit 0
    fi
    if [[ -e $root ]]; then
        lock_installation
        [[ ! -L $root/bin ]] || die "expected a directory: $root/bin"
        [[ ! -L $root/releases ]] || die "expected a directory: $root/releases"
        [[ ! -e $root/current || -L $root/current ]] || die "expected a symlink: $root/current"
        if [[ -L $root/current ]]; then
            active=$(readlink "$root/current")
            [[ $active == releases/* && ${active#releases/} =~ $version_pattern ]] ||
                die "unexpected release pointer: $root/current"
        fi
        remove_bins=()
        for binary in "${managed_binaries[@]}"; do
            launcher=$root/bin/$binary
            if [[ -L $launcher ]]; then
                [[ $(readlink "$launcher") == "../current/bin/$binary" ]] ||
                    die "unexpected launcher: $launcher"
            elif [[ -e $launcher ]]; then
                [[ -f $launcher && -f $root/current/bin/$binary ]] &&
                    cmp -s "$launcher" "$root/current/bin/$binary" ||
                    die "unexpected launcher: $launcher"
            else
                continue
            fi
            remove_bins+=("$launcher")
        done
        for launcher in ${remove_bins[@]+"${remove_bins[@]}"}; do
            rm -f -- "$launcher"
        done
        rm -f -- "$root/current"
        # KIANA_INSTALL_ROOT may be shared. Only remove versions with a
        # Kiana payload and the digest marker written by our installers.
        for release in "$root/releases/"*; do
            [[ ${release##*/} =~ $version_pattern && -d $release && ! -L $release &&
                -f $release/bin/kiana && -f $release/.archive-sha256 &&
                ! -L $release/.archive-sha256 ]] || continue
            [[ $(<"$release/.archive-sha256") =~ ^[0-9a-fA-F]{64}$ ]] || continue
            rm -rf -- "$release"
        done
        for directory in "$root/releases" "$root/.self-update-staging"; do
            if [[ -d $directory && ! -L $directory ]]; then
                rm -d -- "$directory" 2>/dev/null || :
            fi
        done
    fi
    printf 'Uninstalled Kiana from %s\n' "$root"
    exit 0
fi

os=$(uname -s)
arch=$(uname -m)
case "$os:$arch" in
    Linux:x86_64|Linux:amd64) platform=linux-x64; workflow_platform=linux-x86_64 ;;
    Linux:aarch64|Linux:arm64) platform=linux-arm64; workflow_platform=linux-aarch64 ;;
    Darwin:x86_64|Darwin:amd64) platform=darwin-x64; workflow_platform=macos-x86_64 ;;
    Darwin:arm64|Darwin:aarch64) platform=darwin-arm64; workflow_platform=macos-aarch64 ;;
    *) die "unsupported platform: $os $arch" ;;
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

openssl_with_rawin() {
    local brew_prefix='' candidate
    if [[ $(openssl pkeyutl -help 2>&1 || :) == *-rawin* ]]; then
        printf '%s\n' openssl
        return
    fi
    if [[ $os == Darwin ]]; then
        if command -v brew >/dev/null 2>&1; then
            brew_prefix=$(brew --prefix openssl@3 2>/dev/null || :)
        fi
        for candidate in "${brew_prefix:+$brew_prefix/bin/openssl}" \
            /opt/homebrew/opt/openssl@3/bin/openssl /usr/local/opt/openssl@3/bin/openssl; do
            if [[ -x $candidate && $("$candidate" pkeyutl -help 2>&1 || :) == *-rawin* ]]; then
                printf '%s\n' "$candidate"
                return
            fi
        done
    fi
    return 1
}

hex_to_der() {
    local hex=$1 offset byte
    for ((offset = 0; offset < ${#hex}; offset += 2)); do
        printf -v byte '\\0%03o' "$((16#${hex:offset:2}))"
        printf '%b' "$byte"
    done
}

verify_release_manifest() {
    local public_key=$1 archive_name=$2 checksum=$3 version=$4
    local manifest=$scratch/manifest.json signature=$scratch/manifest.json.sig
    local der=$scratch/release-public-key.der openssl_bin=''
    [[ $public_key =~ ^[[:xdigit:]]{64}$ ]] || die 'KIANA_RELEASE_PUBLIC_KEY must be a 64-character hex Ed25519 public key'
    command -v python3 >/dev/null 2>&1 || die 'Python 3 is required to read the signed release manifest'

    download manifest.json "$manifest" || die 'could not download manifest.json'
    download manifest.json.sig "$signature" || die 'could not download manifest.json.sig'
    [[ $(wc -c < "$signature") -eq 64 ]] || die 'manifest.json.sig must be a raw 64-byte Ed25519 signature'

    # RFC 8410 SubjectPublicKeyInfo header followed by the 32-byte public key.
    if openssl_bin=$(openssl_with_rawin); then
        hex_to_der "302a300506032b6570032100$public_key" > "$der"
        "$openssl_bin" pkeyutl -verify -rawin -pubin -keyform DER -inkey "$der" \
            -in "$manifest" -sigfile "$signature" >/dev/null || die 'release manifest signature verification failed'
        public_key=''
    fi

    python3 - "$manifest" "$signature" "$public_key" "$archive_name" "$checksum" "$version" <<'PY'
import json
from pathlib import Path
import sys

path, signature_path, public_key, archive, checksum, version = sys.argv[1:]
if public_key:
    key = bytes.fromhex(public_key)
    signature = Path(signature_path).read_bytes()
    message = Path(path).read_bytes()
    try:
        from cryptography.exceptions import InvalidSignature, UnsupportedAlgorithm
        from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey
    except ImportError:
        pass
    else:
        try:
            Ed25519PublicKey.from_public_bytes(key).verify(signature, message)
            public_key = ""
        except (InvalidSignature, ValueError):
            sys.exit("install.sh: release manifest signature verification failed")
        except UnsupportedAlgorithm:
            pass
    if public_key:
        try:
            from nacl.exceptions import BadSignatureError
            from nacl.signing import VerifyKey
        except ImportError:
            sys.exit(
                "install.sh: Ed25519 verification requires OpenSSL pkeyutl -rawin "
                "(on macOS: brew install openssl@3) or Python cryptography/PyNaCl"
            )
        try:
            VerifyKey(key).verify(message, signature)
        except BadSignatureError:
            sys.exit("install.sh: release manifest signature verification failed")

try:
    with open(path, encoding="utf-8") as source:
        manifest = json.load(source)
except (OSError, ValueError) as error:
    sys.exit(f"install.sh: invalid signed release manifest: {error}")

if (
    not isinstance(manifest, dict)
    or type(manifest.get("schemaVersion")) is not int
    or manifest["schemaVersion"] != 1
    or not isinstance(manifest.get("artifacts"), dict)
):
    sys.exit("install.sh: invalid signed release manifest schema")
if manifest.get("version") not in (version, "v" + version):
    sys.exit("install.sh: signed release manifest version does not match SHA256SUMS")
digest = manifest["artifacts"].get(archive)
if not isinstance(digest, str) or digest.lower() != checksum:
    sys.exit(f"install.sh: SHA256SUMS does not match the signed release manifest for {archive}")
PY
}

scratch=$(mktemp -d "${TMPDIR:-/tmp}/kiana-install.XXXXXXXX")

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
if [[ ${KIANA_RELEASE_PUBLIC_KEY+x} ]]; then
    verify_release_manifest "$KIANA_RELEASE_PUBLIC_KEY" "$archive" "$expected" "${asset_tag#v}"
fi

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
# Legacy archives contain none of these files. Never install a partial client bundle.
for meta in "${codex_metadata[@]}"; do
    if [[ -e $payload/kiana-codex || -e $payload/$meta ]]; then
        [[ -f $payload/kiana-codex && -f $payload/$meta ]] ||
            die "$archive must include kiana-codex and $meta together"
    fi
done
binaries=(kiana)
for binary in "${managed_binaries[@]:1}"; do
    if [[ -f $payload/$binary ]]; then
        [[ -x $payload/$binary ]] || die "$archive does not contain an executable $binary"
        binaries+=("$binary")
    fi
done

lock_installation
for directory in "$root/releases" "$root/bin"; do
    [[ ! -L $directory ]] || die "expected a directory: $directory"
    mkdir -p -- "$directory"
done

version=${asset_tag#v}
target=releases/$version
release=$root/$target
[[ ! -e $root/current || -L $root/current ]] || die "expected a symlink: $root/current"
for binary in "${binaries[@]}"; do
    if [[ -e $root/bin/$binary || -L $root/bin/$binary ]]; then
        [[ -L $root/bin/$binary && $(readlink "$root/bin/$binary") == "../current/bin/$binary" ]] ||
            die "already exists: $root/bin/$binary"
    fi
done

stage=$(mktemp -d "$root/releases/.install.XXXXXXXX")
if [[ -e $release || -L $release ]]; then
    # The marker identifies the original download. Compare the installed bytes too,
    # since the marker can outlive a modified binary or a replaced bin directory.
    [[ ! -L $release && ! -L $release/bin && -f $release/.archive-sha256 && ! -L $release/.archive-sha256 ]] &&
        [[ $(cat "$release/.archive-sha256") == "$expected" ]] ||
        die "existing release differs from $archive: $release"
    for binary in "${binaries[@]}"; do
        [[ -f $release/bin/$binary && -x $release/bin/$binary && ! -L $release/bin/$binary ]] &&
            cmp -s "$payload/$binary" "$release/bin/$binary" ||
            die "existing release differs from $archive: $release/bin/$binary"
    done
    if [[ ! -f $payload/kiana-codex && ( -e $release/bin/kiana-codex || -L $release/bin/kiana-codex ) ]]; then
        die "existing release differs from $archive: $release/bin/kiana-codex"
    fi
    for name in "${codex_metadata[@]}"; do
        if [[ -f $payload/$name || -e $release/bin/$name || -L $release/bin/$name ]]; then
            [[ -f $payload/$name && -f $release/bin/$name && ! -L $release/bin/$name ]] &&
                cmp -s "$payload/$name" "$release/bin/$name" ||
                die "existing release differs from $archive: $release/bin/$name"
        fi
    done
else
    mkdir -p "$stage/release/bin"
    chmod 755 "$stage/release" "$stage/release/bin"
    for binary in "${binaries[@]}"; do
        cp -p -- "$payload/$binary" "$stage/release/bin/"
    done
    for meta in CHANGELOG.md LICENSE NOTICE "${codex_metadata[@]}"; do
        if [[ -f $payload/$meta ]]; then cp -- "$payload/$meta" "$stage/release/bin/"; fi
    done
    printf '%s\n' "$expected" > "$stage/release/.archive-sha256"
    new_release=$release
    mv -- "$stage/release" "$release"
fi

# Stable launchers share the current release pointer, so one rename activates the release.
for binary in "${binaries[@]}"; do
    if [[ ! -L $root/bin/$binary ]]; then
        ln -s "../current/bin/$binary" "$root/bin/$binary"
        new_bins+=("$binary")
    fi
done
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
# A version selected explicitly may predate the bundled client.
if [[ ! -f $payload/kiana-codex && -L $root/bin/kiana-codex &&
      $(readlink "$root/bin/kiana-codex") == "../current/bin/kiana-codex" ]]; then
    rm -f -- "$root/bin/kiana-codex"
fi
printf 'Installed Kiana %s at %s/bin/kiana\n' "$version" "$root"
