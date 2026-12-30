//! 非独立安装的 `kiana update --check`。
//!
//! 独立安装由 [`crate::self_update`] 直接读取签名清单；其他安装方式（npm、bun、
//! pnpm、brew 等）没有独立发布目录，这里只查询最新版本并告诉用户当前版本、最新版本
//! 和对应安装渠道的更新命令。只读：不下载、不写设置。

use kiana_core::changelog::{
    VersionCheckOptions, format_version_check_error, get_latest_kiana_release,
    is_newer_package_version,
};
use kiana_core::config::VERSION;

use crate::cli::Output;
use crate::install_context::InstallMethod;
use crate::self_update::action::UpdateAction;

/// 查询最新版本并打印检查结果。
///
/// 返回退出码：发现新版本 10，已是最新 0，查询或生成更新命令失败 1。
/// `managed` 为 true 时使用 managed 安装的更新命令（`kiana update --self`），
/// 因为 managed 安装路径不含独立版的 `current` 链接，自动识别可能误判为包管理器安装。
pub(crate) async fn run(managed: bool, output: &Output) -> i32 {
    let latest = match get_latest_kiana_release(
        VERSION,
        &VersionCheckOptions {
            retry: Some(true),
            ..VersionCheckOptions::default()
        },
    )
    .await
    {
        Ok(Some(latest)) => latest,
        Ok(None) => {
            let message = if kiana_core::changelog::is_version_check_configured() {
                "Could not determine latest Kiana version.".to_string()
            } else {
                "Could not determine latest Kiana version: KIANA_API_BASE_URL is not configured."
                    .to_string()
            };
            output.write_line_stderr(&format!("Error: {message}"));
            return 1;
        }
        Err(error) => {
            output.write_line_stderr(&format!(
                "Error: Could not determine latest Kiana version: {}",
                format_version_check_error(&error)
            ));
            return 1;
        }
    };

    if !is_newer_package_version(&latest.version, VERSION) {
        output.write_line_stdout(&format!(
            "Kiana {VERSION} is up to date (latest {})",
            latest.version
        ));
        return 0;
    }

    let method = if managed {
        InstallMethod::Standalone
    } else {
        InstallMethod::detect()
    };
    let action = match UpdateAction::from_install_context(method, &latest.version) {
        Ok(action) => action,
        Err(error) => {
            output.write_line_stderr(&format!("Error: {error}"));
            return 1;
        }
    };

    output.write_line_stdout(&format!(
        "Kiana {} is available (installed {VERSION})",
        latest.version
    ));
    if action.command_args().is_some() {
        output.write_line_stdout(&format!("Update with: {}", action.command_str()));
    } else {
        output.write_line_stdout(&format!("Update instructions: {}", action.command_str()));
    }
    10
}
