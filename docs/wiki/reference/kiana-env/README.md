# kiana-env

`kiana-env` is Kiana's remote execution environment daemon. With `kiana --remote`, the Kiana process manages the session, credentials, and model requests locally. Workspace file and shell tools such as `read`, `write`, `edit`, `ls`, `find`, `grep`, and `bash` run on the SSH target through the daemon.

```sh
kiana --remote ssh://user@build-host:2222/srv/project
kiana --remote user@build-host:/srv/project
kiana --remote ssh://user@build-host --remote-cwd /srv/project
```

The SSH client in `kiana-tools::remote` uses strict host-key verification against `~/.ssh/known_hosts` and noninteractive authentication. It detects the target platform, checks the daemon's SHA-256, uploads it when needed, and starts it over SSH. Use `KIANA_ENV_DAEMON` to supply a binary built for the remote target. The v0.1.0 CLI archives omit this daemon. Build `kiana-env` for the target host with the matching source tag. A same-platform build can also use a sibling `kiana-env` executable. Custom distributions can provide `bin/kiana-env-<platform>-<arch>/kiana-env` (with `.exe` on Windows).

The daemon speaks length-prefixed frames over stdin and stdout. It uses `kiana-json` for the JSON header and carries file and command bytes as raw payload. In addition to workspace tool operations, the frame protocol supports file watches, PTYs, cancellation, and output flow control. See the [wire protocol](protocol.md), [execution semantics](semantics.md), and [Rust tool integration](../../../../crates/kiana-tools/src/remote/tool_operations.rs).

## Diagnostics and development

Run `kiana-env doctor` on the target to report the platform, default shells, PTY and file-watch capability, handle limit, and temporary directory access as JSON. A completed report exits with status 0 even when individual checks fail. Run `kiana-env --help` or `kiana-env --version` to identify the deployed executable.

The client starts `kiana-env serve --token <hex>` and checks the echoed handshake before sending frames. On Unix, a custom protocol client may use `--detach` and later `--resume-session` to replay missed frames within the retention window. See [liveness and reconnection](protocol.md#liveness).

```sh
cargo build --locked -p kiana-coding-agent -p kiana-env
cargo test --locked -p kiana-env
```

Rust callers can use `kiana_env::bash_session::BashSession` to run multiple commands in a single Bash process. Its PTY transport preserves shell state such as the working directory and environment between commands.
