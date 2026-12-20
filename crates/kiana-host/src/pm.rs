//! PM-only service mode. Does not open a project, load extensions or
//! instantiate a tool host.
use std::{ffi::OsString, process::ExitCode};

pub(super) fn start(args: impl Iterator<Item = OsString>) -> ExitCode {
    let args: Vec<_> = args.collect();
    let address = match args.as_slice() {
        [] => "127.0.0.1:8788",
        [listen, addr] if listen == "--listen" => addr.to_str().unwrap_or_default(),
        _ => {
            super::write_cli_stderr(format_args!("kiana-host pm [--listen 127.0.0.1:8788]\n"));
            return if args.len() == 1 && args[0] == "--help" {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(2)
            };
        }
    };
    let Ok(addr) = address.parse::<std::net::SocketAddr>() else {
        super::write_cli_stderr(format_args!("请提供本机回环地址和监听端口。\n"));
        return ExitCode::from(2);
    };
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return ExitCode::FAILURE;
    };
    let local = tokio::task::LocalSet::new();
    let result = local.block_on(
        &runtime,
        kiana_server::personal_pm::serve(addr, |actual| {
            use std::io::Write;
            let value = serde_json::json!({"mode":"pm","origin":format!("http://{actual}")});
            let mut out = std::io::stdout().lock();
            writeln!(out, "{}", kiana_json::stringify_native(&value))?;
            out.flush()
        }),
    );
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(reason) => {
            super::write_cli_stderr(format_args!("{reason}\n"));
            ExitCode::FAILURE
        }
    }
}
