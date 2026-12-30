//! 为 doctor 探测语言服务器和辅助程序的可用性，区分程序发现与实际会话状态。

use std::ffi::OsStr;
use std::fs;
use std::path::Path;

use kiana_config::settings::layers::ConfigLayers;
use kiana_tools::lsp::LspToolOptions;

use super::Check;

pub(super) struct LspHealth {
    pub(super) check: Check,
    pub(super) configured: usize,
    pub(super) available: usize,
}

pub(super) fn lsp_health(layers: &ConfigLayers, cwd: &Path) -> LspHealth {
    let options = layers
        .resolve()
        .ok()
        .and_then(|merged| {
            merged
                .value()
                .get("tools")
                .and_then(LspToolOptions::from_tools_value)
        })
        .unwrap_or_default();
    let mut configured = 0;
    let mut available = 0;
    for server in options
        .named_servers
        .values()
        .chain(&options.servers)
        .filter(|server| !server.disabled && !server.command.trim().is_empty())
    {
        configured += 1;
        let inherited_path = std::env::var_os("PATH");
        let path = server
            .env
            .get("PATH")
            .map(OsStr::new)
            .or(inherited_path.as_deref());
        if executable_available(OsStr::new(&server.command), cwd, path) {
            available += 1;
        }
    }
    let check = if configured == 0 {
        Check::warn(
            "lsp",
            "no language server configured and enabled",
            "configure a language server under tools.lsp.servers",
        )
    } else if available < configured {
        Check::warn(
            "lsp",
            format!("{available} of {configured} configured server executables available"),
            "check the configured commands and the PATH used by each language server",
        )
    } else {
        Check::ok(
            "lsp",
            format!("{available} configured server executables available"),
        )
    };
    LspHealth {
        check,
        configured,
        available,
    }
}

pub(super) fn sidecar_check(cwd: &Path) -> Check {
    let binary = format!("kiana-host{}", std::env::consts::EXE_SUFFIX);
    let executable = OsStr::new(&binary);
    let explicit = std::env::var_os("KIANA_DESKTOP_HOST_BIN").filter(|path| !path.is_empty());
    let available = if let Some(path) = explicit {
        is_executable(&cwd.join(path))
    } else {
        std::env::current_exe().ok().is_some_and(|path| {
            path.parent()
                .is_some_and(|parent| is_executable(&parent.join(executable)))
        }) || executable_available(executable, cwd, std::env::var_os("PATH").as_deref())
    };
    if available {
        Check::ok("sidecar", "kiana-host executable available")
    } else {
        Check::warn(
            "sidecar",
            "kiana-host executable unavailable",
            "verify the desktop installation or set KIANA_DESKTOP_HOST_BIN to the sidecar path",
        )
    }
}

fn executable_available(command: &OsStr, cwd: &Path, path: Option<&OsStr>) -> bool {
    let executable = Path::new(command);
    let check = |path: &Path| {
        if cfg!(windows) && path.extension().is_none() {
            ["exe", "cmd", "bat"]
                .iter()
                .any(|extension| is_executable(&path.with_extension(extension)))
        } else {
            is_executable(path)
        }
    };
    if executable.is_absolute() || executable.components().count() > 1 {
        check(&cwd.join(executable))
    } else {
        path.is_some_and(|path| {
            std::env::split_paths(path).any(|dir| check(&cwd.join(dir).join(executable)))
        })
    }
}

fn is_executable(path: &Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 == 0 {
            return false;
        }
    }
    metadata.is_file()
}

/// 只报告本地入口和配置文件的存在，不执行配置或探测工具版本。
pub(super) fn prettier_check(cwd: &Path) -> Option<Check> {
    let root = cwd.canonicalize().ok()?;
    let command = if cfg!(windows) {
        "node_modules/.bin/prettier.cmd"
    } else {
        "node_modules/.bin/prettier"
    };
    // npm 在 Unix 上通常放置指向同一项目内 Prettier 的符号链接。
    let executable = root.join(command).canonicalize().ok()?;
    if !executable.starts_with(&root) || !is_executable(&executable) {
        return None;
    }
    let config = [
        ".prettierrc",
        ".prettierrc.json",
        ".prettierrc.yaml",
        ".prettierrc.yml",
        ".prettierrc.toml",
        ".prettierrc.js",
        ".prettierrc.cjs",
        ".prettierrc.mjs",
        "prettier.config.js",
        "prettier.config.cjs",
        "prettier.config.mjs",
    ]
    .into_iter()
    .find(|name| {
        root.join(name)
            .canonicalize()
            .is_ok_and(|path| path.starts_with(&root) && path.is_file())
    })?;
    Some(Check::ok(
        "formatter.prettier",
        format!(
            "发现 {config} 和项目内的 Prettier。建议先在沙箱中用 ./{command} --check ./文件路径 检查一个改过的文件。未运行命令，未启用自动格式化。"
        ),
    ))
}
