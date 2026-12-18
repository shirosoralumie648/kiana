# Semantics

The Rust client is `kiana-tools::remote`. It resolves paths for the target system and sends framed requests to
`kiana-env`, which performs the corresponding operations on that machine.

## Split of work

| Concern | Where |
|---|---|
| Path resolution: `~` (remote home), `file://`, relative to `cwd`; on Windows drive-relative paths against the remote's working directories | client, the remote system's `path` rules |
| Abort checkpoints of each method | client |
| Error code mapping (`ENOENT` → `not_found`, ...) | client |
| `readFile`'s read sizes, size limit and decoding (`StringDecoder`, byte-order mark kept) over the daemon's `open(path, "r")` | client |
| `writeFile` in 512 KiB writes with an abort check before each; `appendFile` without checks | client, over one open file |
| Line reader | client, positional reads and streaming decoding |
| Watching: snapshots, native events, polling | daemon |
| Timeout validation, result precedence (callback error, timeout, abort, exit code) | client and daemon |
| System calls, processes, spill files, line scans | daemon |
| Command output decoding: per stream, WHATWG UTF-8, only a leading byte-order mark dropped | daemon (`encoding_rs`) |

## Rules the standard libraries do not follow

- Recursive `mkdir`: an existing directory is fine, an existing file fails with `EEXIST`, a file in the way of a parent
  fails with `ENOTDIR`. Writes create missing parents this way.
- `rm`: a missing path fails unless `force`; a directory without `recursive` fails with `ERR_FS_EISDIR`
  (`FileError` code `unknown`).
- `mkdtemp`: `mkdtemp(3)` of `<tmpdir>/<prefix>XXXXXX`; the prefix is joined with POSIX `path.join`, so `../x` works.
- `tmpdir`: `TMPDIR`, `TMP`, `TEMP`, then `/tmp` (Termux: `$PREFIX/tmp`), trailing slash removed.
- `listDir`: names in byte order, like libuv's `scandir`; fails if any entry cannot be lstat'ed. `openDirReader` keeps
  directory order, skips entries removed meanwhile, and fills each page after skipping. Names that are not UTF-8 are
  decoded with replacement characters and lstat'ed under that name, so they fail with `ENOENT` as in Node.
- `openBinaryReader`: nonblocking open; directories fail with `is_directory`, other non-regular files with `invalid`;
  `noFollow` refuses a final symbolic link (`O_NOFOLLOW`).
- `readBinaryFile`, `readTextFile` and `openTextLineReader` open any file like `open(path, "r")`: `/dev/null` reads
  empty, a FIFO blocks until it has a writer, and a directory fails when read (a line reader at `readLine`). A regular
  file is read up to its size at open; other files to their end.
- `listFiles` has no `NodeExecutionEnv` counterpart: the daemon implements it for remote and local environments
  alike (`LocalExecutionEnv` runs a daemon on the same machine), so both list with the same code. Unlike `fd`,
  symbolic links are not followed; unlike `git ls-files`, a tracked file that matches an ignore rule is left out.
- `readBinaryFile` returns a `Buffer`, reader reads a plain `Uint8Array`, as Node does.
- Windows: error codes are libuv's translations; `rm` of a symbolic link or junction to a directory removes the link;
  creating a file where a directory exists fails with `EISDIR`; modification times before 1970 are negative.

## Commands

- A string runs through the shell: a configured `shellPath` that does not exist (following links) fails with
  `shell_unavailable`; otherwise `/bin/bash`, `which bash`, then `sh`, with `-c`. An argv array runs its program
  directly; on Windows it is searched like libuv does (working directory, then `PATH`, adding `.com` and `.exe`), and
  batch files are refused. With `loginShell: true`, the shell loads its login startup configuration. For argv the
  daemon forwards the exact arguments as positional parameters to a Bash-compatible login shell.
- The working directory must exist (`spawn_error`).
- Environment: with `inheritEnv` (default), the daemon's environment, then `shellEnv`, then `env`; without it, only
  `env`.
- On Unix each command gets a new session (process group), default signal dispositions and an empty signal mask.
  Linux also delivers `SIGTERM` to the command if the daemon dies abruptly. Timeout, abort and daemon shutdown send
  `SIGTERM`, then force termination after the grace period (2000 ms by default). A second abort or an explicit
  `SIGKILL` forces termination immediately. Windows uses a targeted console break where the child group shares the
  daemon console, with Job Object termination as the fallback after grace.
- After the process exits, output is collected until both pipes end, 100 ms pass without output, or one second
  elapses after exit. The command timeout still applies during draining. The pipes close when the request settles,
  even if a descendant keeps them open.
- An abort settles as `aborted`. Explicit signals preserve exit status semantics. A forced kill on Unix settles
  with exit code 137 unless the operation was also aborted or timed out.
- A process killed by a signal reports `128 + signal`.
- `pipeStdin: true` opens a non-PTY stdin pipe. Ordered `execWrite` requests queue binary chunks, and `eof: true`
  closes the pipe after all accepted chunks have been written. `EAGAIN` means the caller can retry the same chunk.
- Spill: once the output crosses `spill.afterBytes` or `spill.afterLines` (counted over raw chunks in arrival order, as
  Node counts), the raw output goes to `kiana-output-<uuid>.log` in a fresh `tmp-` directory. The first 256 MiB are
  saved by default. A lower `spill.maxBytes` limit or an I/O failure closes the log and preserves the bytes already
  saved. The command continues to run, with truncation statistics and any existing log path reported on settlement.

## Watching

- The daemon runs its filesystem watcher next to the files: native events (inotify, FSEvents) only trigger a
  debounced rescan, and changes are the difference between snapshots plus the event paths. Reads are not events.
- Windows and network or FUSE file systems poll, as `NodeExecutionEnv` does; running out of native watches switches to
  polling and reports `overflow`.
- When the connection is lost, the client opens the watcher again once a new daemon starts and reports `overflow`.
