//! 同步生成设置文件的 JSON Schema。缺省写标准输出，`--out <path>` 写指定文件。
//! 参数无效或写出失败时返回非零退出码。

use std::env;
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;

use kiana_config::atomic_file::{AtomicWriteMode, write_atomic};
use kiana_config::settings::schema_meta::settings_schema_json;

fn run() -> io::Result<()> {
    let mut args = env::args_os().skip(1);
    let output = match (args.next(), args.next()) {
        (None, None) => None,
        (Some(flag), Some(path)) if flag == "--out" && args.next().is_none() => Some(path),
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "用法：kiana-settings-schema [--out <path>]",
            ));
        }
    };

    let schema = settings_schema_json();
    match output {
        Some(path) => write_atomic(
            Path::new(&path),
            schema.as_bytes(),
            AtomicWriteMode::ProjectShared,
        ),
        None => io::stdout().lock().write_all(schema.as_bytes()),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("kiana-settings-schema: {error}");
            ExitCode::FAILURE
        }
    }
}
