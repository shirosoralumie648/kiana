# Run inside the image without the Docker socket. First invocation is root,
# inspecting the entire unmounted image. Second invocation is the actor UID
# with the prepared repository bound exactly where the actor reads it.
set -eu
case "$1" in
    isolation)
        for root in /app /testbed; do
            if [ -d "$root" ]; then
                test -z "$(find "$root" -mindepth 1 -maxdepth 1 ! -name node_modules ! -name .venv ! -name venv -print -quit)"
            fi
        done
        for path in /tests /solution /logs /build.sh /preprocess.sh /var/run/docker.sock /run/containerd/containerd.sock; do
            test ! -e "$path"
        done
        find / -xdev -name .git -print -quit > /tmp/actor-history
        test ! -s /tmp/actor-history
        find / -xdev -type f \( -name gold_patch.diff -o -name test_patch.patch \) -print -quit > /tmp/actor-patches
        test ! -s /tmp/actor-patches
        echo "Kiana original binary SHA-256 $(cat /opt/eval-kiana/original.sha256)"
        sha256sum /usr/local/bin/kiana
        sha256sum -c /opt/eval-kiana/libraries.sha256
        cat /opt/eval-kiana/libraries.sha256
        /opt/eval-kiana/lib/ld-linux-x86-64.so.2 --list /usr/local/bin/kiana > /tmp/kiana.linked
        awk '$2 == "=>" && $3 !~ /^\/opt\/eval-kiana\/lib\// { bad=1 } END { exit bad }' /tmp/kiana.linked
        cat /tmp/kiana.linked | sed 's/ (0x[0-9a-f]*)//g'
        getconf GNU_LIBC_VERSION
        echo 'Image isolation checks passed'
        ;;
    workspace)
        test "$(id -u)" -ne 0
        test ! -e /var/run/docker.sock
        test "$(pwd)" = /workspace
        test "$(git rev-list --count --all)" = 1
        for cli in kiana claude codex rg git; do command -v "$cli"; timeout 15 "$cli" --version; done
        case "$2" in
            JavaScript|TypeScript)
                node --version
                npm --version
                test -r package.json
                if [ "$2" = JavaScript ]; then dep=mocha; else dep=typescript; fi
                node -e 'console.log(require.resolve(process.argv[1], {paths:[process.cwd()]}))' "$dep"
                test -d node_modules
                ;;
            Python)
                python3 --version
                python3 -m pytest --version
                python3 -c 'import importlib.util, pathlib, sys; spec=importlib.util.find_spec(sys.argv[1]); assert spec and spec.origin, spec; print(pathlib.Path(spec.origin).resolve().relative_to("/workspace"))' "$3"
                ;;
            Go)
                go version
                test -d "$(go env GOMODCACHE)"
                go env GOMODCACHE
                module=$(find . -name go.mod ! -path '*/vendor/*' -print | sort | head -1)
                test -n "$module"
                cd "$(dirname "$module")"
                GOPROXY=off GOCACHE=/tmp/go-cache go list -mod=readonly -m
                ;;
            *) exit 2 ;;
        esac
        ;;
    *) exit 2 ;;
esac
