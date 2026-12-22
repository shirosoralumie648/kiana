# kiana-env wire protocol

Version 1. The client starts `kiana-env serve --token <hex>` (over `ssh`, or directly in tests) and talks to it over the
process's stdin and stdout. stderr is diagnostic text for logs only.

## Sync

Shell startup files may print to stdout before the daemon runs. The daemon's first output is the line
`KIANA-ENV <token>\n`, with the token from its command line. Tokens must contain one or more ASCII hexadecimal
characters. The client discards everything before the handshake line. Subsequent stdout bytes carry frames.

## Frames

Every frame, in both directions:

```text
u32 length      bytes after this field
u8  type
u32 id          request id; 0 for frames that belong to no request
u32 jsonLength
json            UTF-8 JSON object, jsonLength bytes
bytes           raw payload, the remaining length - 9 - jsonLength bytes
```

All integers are big-endian. A frame is at most 16 MiB. Commands split large output at UTF-8 character boundaries.
A request whose JSON does not parse gets an `EINVAL` error. Input framing errors end the connection. An oversized
reply returns `E2BIG` for that request.

| type | name | direction | meaning |
|---|---|---|---|
| 1 | request | client → daemon | `json.op` names the operation |
| 2 | result | daemon → client | success of request `id`; the request is finished |
| 3 | error | daemon → client | failure of request `id`; the request is finished |
| 4 | event | daemon → client | progress of a running request (`exec` and `pty` output, `watch` changes), not finishing it |
| 5 | cancel | client → daemon | cancel request `id`; see below |
| 6 | ping | both | liveness; the receiver ignores it |

Errors are `{ code, message, syscall?, path? }`. `code` is a Node-style error code (`ENOENT`, `EISDIR`,
`ERR_FS_EISDIR`, ...) or one of the execution codes `shell_unavailable`, `spawn_error`, `timeout`, `aborted`, `unknown`.
Messages are diagnostic; only codes are part of the contract.

Paths are absolute JSON strings; the client resolves relative paths, `~` and `file://` URLs before sending. Strings are
sent well-formed (lone surrogates become U+FFFD) and encoded as UTF-8, as Node encodes string paths and arguments. File
contents and output travel as raw payload bytes.

## Cancellation

A cancel names one request. The daemon registers each request before running it, so a cancel sent right after its
request is retained. Cancellation and timeout of an `exec` or `pty` send `SIGTERM` to the process group on Unix, wait
for `graceMs` (0–60,000 ms, default 2,000), then kill a group that remains. Supply `graceMs` on the start request
or override it in a cancel frame. The terminal failure is `aborted` or `timeout`. A repeated abort escalates
immediately. `{ mode: "kill" }` forces termination immediately and returns the killed process's status. An
explicit `signal { target, signal }` operation or cancel frame `{ mode: "signal", signal }` accepts `SIGINT`,
`SIGTERM` or `SIGKILL`. An explicit signal leaves the execution request running until the process exits.
Windows sends a targeted Ctrl+Break when console process-group delivery is available and uses Job Object termination
for forced cleanup. `scanLines` stops between chunks and `listFiles` between entries, with `aborted`.
`watch` stops and finishes with `{}`.

## Scheduling

File operations run on a fixed pool of worker threads. `exec`, `pty`, `watch` and Bash commands run on dedicated
threads. PTY input and control operations and `execWrite` are handled in arrival order by the thread that reads
frames. Chunk writes to one handle run in arrival order. Small replies, pings and `watch` events have priority over
queued bulk output. Large replies and `exec` or `pty` terminal replies share the bulk queue to preserve output order.
Both queues have byte budgets. Unwindowed command and terminal readers slow down when more than 4 MiB is unsent.
The daemon accepts up to 64 active requests. A duplicate active request ID and a full request registry both return
`EBUSY`, with a diagnostic identifying the specific condition.

## Liveness

Each side sends `ping` every 5 seconds. In the default mode, 30 seconds without input bytes, stdin EOF, or a Unix
`SIGTERM`, `SIGHUP` or `SIGINT` starts process-group cleanup and ends the daemon. `--silence-timeout-ms` configures
the connected heartbeat threshold. `--keepalive-grace-ms` also sets it for a plain connection when the explicit
silence timeout is omitted. Handles belong to the daemon that opened them.

Before cleaning up on heartbeat timeout or a termination signal, the daemon writes one JSON line to stderr with
`event: "shutdown"` and `active_process_groups`. A timeout reports `reason: "heartbeat_timeout"`, `elapsed_ms` and
`limit_ms`. A signal reports `reason: "signal"` and `signal`. A clean stdin EOF exits silently.

With the Unix `detachResume` feature, start `serve --token <hex> --detach [--keepalive-grace-ms <ms>]`.
The daemon runs in an independent OS session, with a relay for the original stdio connection. EOF, broken output
or heartbeat timeout releases the relay. The worker keeps running commands, terminals and the retained output
for the detached grace period (120,000 ms by default), then cleans up the process groups. Both timeout flags take
1–86,400,000 ms. A new relay under the same remote account runs
`serve --token <new-hex> --resume-session <resumeSession>` using the private directory from `hello`. The newest
relay takes ownership and closes any previous relay. Use distinct exec and PTY request IDs throughout one
resumable session.

The detached daemon numbers exec and PTY events and terminal replies with a session-wide `seq`. On the new relay,
send `resume { resumeFromSeq }` with the last fully consumed sequence (0 for the start). Its result
`{ oldestSeq, throughSeq, truncated }` comes before the retained frames with higher sequence numbers and before
new sequenced output. `truncated` signals that some frames after the requested watermark were evicted.
The daemon retains up to 4 MiB of encoded frames and 4,096 frames across the session. Inspect the reply and continue
using the original process request IDs for writes, resizes and signals. Resume covers exec and PTY output and
completion. Confirm file-operation results separately if the relay closes before their replies arrive.

## Operations

`hello { protocol }` → `{ protocol, version, os, arch, home, tmpdir, cwd, driveCwds, pid, features }`. The first
request. `protocol` is the relay protocol version (1). `version` identifies the daemon build and defaults
to the workspace package version (0.1.0 as of 2026-12-23). A build-time `KIANA_ENV_VERSION` with
at least one non-whitespace character overrides the default. `os` and `arch` are Rust's `std::env::consts`
values (`linux`, `android`, `macos`, `windows`; `x86_64`, `aarch64`), which the client's `nodePlatform` maps to Node's
names; `tmpdir` follows the remote Node's `os.tmpdir()` rules; `cwd` and `driveCwds` (Windows' `=C:` variables) are
what Node's `path.resolve` falls back to for drive-relative paths. `shell` reports the detected default command shell
as `{ name, path }` when available. `loginShell` reports the configured login shell path or null. Detached sessions
return `resumeSession` and `keepaliveGraceMs`; `silenceTimeoutMs` reports the connected timeout. `features` lists
additive capabilities and lets clients select requests supported by the current daemon.

`status {}` reports `uptimeMs`, `pid`, `activeRequests` (including the status request), `maxActiveRequests`,
`openHandles`, `maxHandles`, `activeProcesses: [{ id, kind, pid, elapsedMs }]` and `ptyInputBytes`.

File operations take `{ path }` (and the listed fields) and return `{}` unless noted:

| op | fields | result |
|---|---|---|
| `lstat` | | `info` |
| `lstatBatch` | `paths` in place of `path` | `{ entries }` in request order. Each entry is `{ path, info }` or `{ path, error }`. Up to 256 paths and 512 KiB of path bytes. |
| `realpath` | | `{ path }` |
| `write` | `append`, `parents?` (default true), `keep?`, payload | creates missing parents like Node's recursive `mkdir`, opens like `writeFile` (`w`) or `appendFile` (`a`), writes the payload; with `keep`, `{ handle }` for `writeChunk` |
| `writeChunk` | `handle`, payload | appends to a kept write handle; after a failed chunk, later chunks fail with `EBADF` |
| `truncate` | `size` | |
| `fsync` | | |
| `rename` | `to` | |
| `copy` | `to`, `recursive?`, `overwrite?` | Copies files or symlinks in place. Directories require `recursive: true`. Existing files require `overwrite: true`. Symlinks are copied as links and directories are never merged. |
| `mkdir` | `recursive` | |
| `rm` | `recursive`, `force` | Node `fs.rm` semantics |
| `mkdtemp` | (`path` is the prefix) | `{ path }` |
| `open` | `noFollow`, `mode?` | `{ handle, info }` for `openBinaryReader`: nonblocking, regular files only. With `mode: "read"`, Node's `open(path, "r")` of any file, blocking: `{ handle, stat }` or `{ handle, statError }` |
| `pread` | `handle`, `offset?`, `length` | payload; without `offset`, one read at the current position |
| `fstat` | `handle` | `info` |
| `scanLines` | `handle`, `startLine`, `endLine?` | `LineScan` |
| `opendir` | | `{ handle }` |
| `readdir` | `handle`, `max` | `{ entries, done }` |
| `close` | `handle` | |

`listFiles { path, hidden?, gitignore?, exclude?, maxEntries?, maxBytes?, timeoutMs? }` lists the tree below the
directory `path` (feature `listFiles`): files, directories and symbolic links, which are not followed; other kinds of
files are left out, and entries that cannot be read are skipped. The payload holds one record per entry: a kind byte
(`f` file, `d` directory, `l` symbolic link), the path relative to `path` with `/` separators as UTF-8 (names that are
not UTF-8 get replacement characters), and a NUL byte. Records come depth first, siblings in byte order of their
names. The result is `{ count, truncated }`. Entries named `.git` and the names in `exclude` are skipped with
everything below them. `hidden` (default true) includes names starting with `.` (and Windows' hidden files).
`gitignore` (default true) skips, inside git work trees, what the `.gitignore` files of `path`, its subdirectories and
its parents, `.git/info/exclude` and the global excludes file ignore, using the `ignore` crate of `fd` and ripgrep. The
listing stops with `truncated: true` at the first entry beyond `maxEntries` (default 50 000), beyond `maxBytes` of
payload (default 4 MiB, at most the frame limit less 64 KiB), or after `timeoutMs` (default 10 000).
`truncatedReason` identifies the triggering budget as `max_entries`, `max_bytes` or `timeout`. A missing `path`
fails with `ENOENT`, a file with `ENOTDIR`.

`info` is `{ name, kind, size, mtimeSec, mtimeNsec, dev, ino }` with `kind` one of `file`, `directory`, `symlink`, `other`.
`readdir` entries are `{ name, raw?, info }` or `{ name, raw?, error }` when the entry's `lstat` failed. Names are
decoded as UTF-8 with replacement characters, and lstat'ed under that name, as Node does; `raw` holds the original
bytes of a name that is not valid UTF-8, for sorting. Handles are numbers, valid until `close` or the end of the
connection; opening more than 4096 fails with `EMFILE`. Each `readdir` page is limited to 50,000 entries and 1 MiB
of JSON. Request another page until `done` is true.

`exec { command | argv, cwd, env, inheritEnv, shellPath?, loginShell?, pipeStdin?, timeoutMs?, graceMs?, spill?, window? }`
runs a shell string or an argv array. `loginShell: true` loads the login profile before the command. On Unix the
daemon uses the selected `shellPath` or detected login shell. On Windows login execution uses a Bash-compatible
shell. With `pipeStdin: true`, use `execWrite { target, eof? }` with a raw payload. EOF closes stdin after that
frame's bytes. Input is ordered and bounded to 16 MiB and 256 queued frames per command. Retry a frame rejected with
`EAGAIN`. The default execution path opens stdin as before.

While the command runs, `event` frames `{ kind: "output", stream, skipped? }` carry decoded output text as UTF-8
payload. With `window { maxBytes, maxLines, minIntervalMs, bytesPerSecond }`, the next output batch waits for the
previous batch to finish writing. Output outside the window is summarized as `skipped { bytes, newlines,
endsWithNewline }` on the first frame of the next batch. That frame also carries `stdout_skipped` and `stderr_skipped`,
each with the same fields and an independent `endsWithNewline` value. A stream with no skipped text has zero counts
and `endsWithNewline: false`. Retained output keeps its original stream labels and arrival order.

Omit `window` for unwindowed output. When provided, all four fields are required. `maxBytes` and `maxLines` must be
nonnegative integers, with `maxBytes` capped at 16 MiB. `minIntervalMs` and `bytesPerSecond` must be finite and
nonnegative. An optional `spill { afterBytes, afterLines, maxBytes?, dir? }` requires both thresholds to be
nonnegative integers. At least one threshold must be lower than `maxBytes`, which defaults to and is capped at
256 MiB. `dir` selects the directory under which the log is created.
Malformed, incomplete or contradictory configurations return `EINVAL` and identify the relevant option.

After the process exits, the daemon drains output for at most one second. The result is `{ exitCode, spillPath? }`.
If the disk write fails or the cap is reached, the daemon stops appending, retains the stored prefix and lets the
command continue. A truncated spill adds `spillTruncated`, `spillTruncatedReason` (`limit_exceeded` or `io_error`),
`spillBytes`, `spillDroppedBytes` and `spillWarning`. A timeout or cancellation includes these fields and the
log path when available.

`watch { targets, mode?, pollIntervalMs?, maxDirectories? }` starts a filesystem watcher in the daemon. `targets`
are `{ path, recursive, exclude: { hidden, names } }`. Once coverage is established, an event `{ kind: "ready", mode }`
follows. `{ kind: "change", paths }` reports changes. A change batch above the 1 MiB JSON budget emits
`{ kind: "change", overflow: true, mode }` with the current mode. Native watcher failure also emits `overflow`
and switches to polling. `pollIntervalMs` accepts integers from 10 to 86,400,000. A directory budget failure uses
`max_directories` and includes `path` and `maxDirectories` in the error details, both while starting and when
rescanning. A failure after readiness emits `{ kind: "error", code, message }` with any available details and
ends the watch.

`pty { argv?, cwd, env, inheritEnv, cols, rows, timeoutMs?, graceMs? }` runs a program in a pseudo-terminal of `cols` × `rows` cells
(1 to 4096). On Unix the program leads a new session and owns the controlling terminal. Without `argv`, it runs
`SHELL` (from `env`, else the daemon's environment, else `/bin/sh`) as a login shell (`-` before its name).
Windows uses ConPTY and gives each terminal its own Job Object. Without `argv`, it runs the daemon's `COMSPEC`
shell or `cmd.exe`. Systems without ConPTY return `ENOTSUP`.

The environment is built as for `exec`. If the inherited environment has no `TERM`, the daemon defaults to
`xterm-256color` unless the request supplies `TERM`. Once the program runs, an event `{ kind: "started", pid }`
comes first. After that, `{ kind: "output", seq }` events carry raw terminal bytes as payload. Output waits for room on the
connection, like a full pipe. After the program exits, the daemon drains pending output until the terminal
closes, 100 ms pass without output, or one second elapses. It then returns `{ exitCode }`.

While a `pty` request runs, `ptyWrite { target, waitMs? }` writes its payload to the terminal's input, and
`ptyResize { target, cols, rows }` changes its size. Unix programs receive `SIGWINCH` upon resize. The `target`
is the id of the `pty` request. Both return `{}` on success. Input is queued in arrival order. If its 4,096-message
queue or the daemon's 32 MiB pending input budget is full, `ptyWrite` waits up to `waitMs` (0–1,000 ms, default
100). Retry a frame rejected with `EAGAIN`. Accepted writes continue across temporary OS backpressure. Once the
terminal has ended, both operations fail with `EBADF`.

`ptyReplay { target, resumeFromSeq? }` returns raw retained output as a single payload, with
`{ oldestSeq, throughSeq, truncated }`. `throughSeq` is the last sequence included in the payload, or the
requested watermark if no bytes were available. The same 4 MiB and 4,096-frame limits apply to steady connections.

`ptyForeground { target }` reports the terminal's foreground process group when it is not the program's own:
`{ foreground: { pid, name } }`, where `pid` is the group's id and `name` its leader's process name (`null` if unknown),
or `{ foreground: null }` while the program itself is in front. For a shell this tells a running job (an editor, a
build) from the prompt; background jobs are not reported. On Windows it returns `{ foreground: null }`. It
fails with `EBADF` once the terminal has ended.

On Unix, the `bashSession` feature exposes a persistent Bash process. `sessionOpen { cwd, env?, inheritEnv?,
shellPath?, startupSource? }` returns `{ sessionId, pid }`. `startupSource` sources the given file before the
first command. `sessionExec { sessionId, command, timeoutMs?, graceMs? }` runs one command at a time, streams
raw output and returns its `exitCode`. The working directory, environment and functions carry over. While a command
runs, `sessionWrite { sessionId }` accepts binary input and `sessionInterrupt { sessionId }` sends Ctrl-C.
An unresponsive shell is reaped after the cancellation grace period. `sessionClose { sessionId }` closes
the shell and releases its process group.
