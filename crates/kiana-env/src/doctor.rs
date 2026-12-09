//! Read-only environment diagnostics, apart from a temporary file that is removed after probing.

use crate::dispatch::{FEATURES, MAX_HANDLES, PROTOCOL};
use crate::{VERSION, pty, sys};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use serde_json::{Map, Value, json};
use std::env;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;

pub(super) fn report() -> Value {
    let cwd = sys::cwd();
    let temporary_directory = sys::tmpdir();
    let shell = match sys::shell_config(None) {
        Ok(config) => json!({
            "program": config.program,
            "args": config.args,
            "commandOnStdin": config.command_on_stdin,
        }),
        Err(error) => error.to_json(),
    };
    let terminal_check = if cfg!(unix) {
        "pty_allocation"
    } else {
        "conpty_exports"
    };
    let terminal_shell = pty::default_shell(&Map::new());
    let mut pty = availability(pty::probe());
    pty["check"] = json!(terminal_check);
    pty["shell"] = json!(terminal_shell);
    let temporary_error = check_temporary_directory(Path::new(&temporary_directory))
        .err()
        .map(|error| error.to_string());
    json!({
        "version": VERSION,
        "protocol": PROTOCOL,
        "features": FEATURES,
        "os": env::consts::OS,
        "arch": env::consts::ARCH,
        "home": sys::home(),
        "cwd": cwd,
        "shell": shell,
        "pty": pty,
        "watch": watch_capabilities(Path::new(&cwd)),
        "handles": {
            "maxPerConnection": MAX_HANDLES,
            "osOpenFileLimit": os_open_file_limit(),
        },
        "tmpdir": {
            "path": temporary_directory,
            "writable": temporary_error.is_none(),
            "error": temporary_error,
        },
    })
}

fn availability<E: std::fmt::Display>(result: Result<(), E>) -> Value {
    match result {
        Ok(()) => json!({ "available": true }),
        Err(error) => json!({ "available": false, "error": error.to_string() }),
    }
}

fn watch_capabilities(path: &Path) -> Value {
    let native = RecommendedWatcher::new(
        |_event: notify::Result<Event>| {},
        notify::Config::default(),
    )
    .and_then(|mut watcher| watcher.watch(path, RecursiveMode::NonRecursive));
    json!({
        "probePath": path,
        "defaultPolicy": if cfg!(windows) { "polling" } else { "native_with_polling_fallback" },
        "native": availability(native),
        "polling": availability(fs::read_dir(path).map(drop)),
    })
}

fn check_temporary_directory(directory: &Path) -> io::Result<()> {
    let nonce = u128::from_ne_bytes(sys::random_bytes());
    let path = directory.join(format!("kiana-env-doctor-{nonce:032x}.tmp"));
    let mut probe = File::create_new(&path)?;
    let write = probe.write_all(b"kiana-env doctor\n");
    drop(probe);
    let cleanup = fs::remove_file(&path);
    write.and(cleanup)
}

#[cfg(unix)]
fn os_open_file_limit() -> Value {
    let mut limit = std::mem::MaybeUninit::<libc::rlimit>::uninit();
    // SAFETY: getrlimit writes a complete rlimit to the provided pointer on success.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, limit.as_mut_ptr()) } != 0 {
        return json!({ "error": io::Error::last_os_error().to_string() });
    }
    // SAFETY: a successful getrlimit initialized the structure.
    let limit = unsafe { limit.assume_init() };
    let value = |value| {
        if value == libc::RLIM_INFINITY {
            json!("unlimited")
        } else {
            json!(value)
        }
    };
    json!({ "soft": value(limit.rlim_cur), "hard": value(limit.rlim_max) })
}

#[cfg(windows)]
fn os_open_file_limit() -> Value {
    Value::Null
}
