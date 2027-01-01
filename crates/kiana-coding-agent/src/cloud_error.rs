//! 把云端错误类别转成用户看到的文字和下一步。
//!
//! 库 crate 只给出 `CloudError` 类别；只有命令行/终端界面在这里按 `kind()`
//! 查本地化文案，每类给一句不同的下一步。

use kiana_config::cloud::CloudError;
use kiana_selectors::render_core::i18n::{detect_locale_from_env, resolve_supported_locale};

use crate::terminal_ui::locale::Locale;

/// 命令行保留显式语言偏好，否则跟随系统语言。
pub(crate) fn locale_from_env() -> Locale {
    match std::env::var("KIANA_LANG")
        .ok()
        .as_deref()
        .and_then(resolve_supported_locale)
    {
        Some("en") => Locale::English,
        Some(_) => Locale::Chinese,
        None => match detect_locale_from_env().as_str() {
            "zh" | "zh-TW" => Locale::Chinese,
            _ => Locale::English,
        },
    }
}

/// 一行错误 + 一行下一步。`Message` 是调用方自己的句子，原样返回。
pub(crate) fn describe(locale: Locale, error: &CloudError) -> String {
    if let CloudError::Message(message) = error {
        return message.clone();
    }
    let kind = error.kind();
    let message = match error {
        CloudError::Server { status } | CloudError::HttpStatus { status } => {
            let status = status.to_string();
            locale.format(&format!("cloud.error.{kind}"), &[("status", &status)])
        }
        CloudError::CorruptCredentials { path, .. } => {
            locale.format(&format!("cloud.error.{kind}"), &[("path", path)])
        }
        CloudError::Io { context, path, .. } => {
            let detail = locale.text(&format!("cloud.context.{context}"));
            locale.format(
                &format!("cloud.error.{kind}"),
                &[("context", &detail), ("path", path)],
            )
        }
        CloudError::InvalidSavedOrigin { reason } => {
            let detail = locale.text(&format!("cloud.context.saved_origin_{reason}"));
            locale.format(&format!("cloud.error.{kind}"), &[("reason", &detail)])
        }
        _ => locale.text(&format!("cloud.error.{kind}")),
    };
    format!("{message}\n{}", locale.text(&format!("cloud.next.{kind}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn io_error() -> std::io::Error {
        std::io::Error::other("boom")
    }

    #[test]
    fn the_four_cloud_failures_get_distinct_next_steps() {
        for locale in [Locale::Chinese, Locale::English] {
            let steps: Vec<String> = ["offline", "not_signed_in", "session_expired", "server"]
                .iter()
                .map(|kind| locale.text(&format!("cloud.next.{kind}")))
                .collect();
            assert!(steps.iter().all(|step| !step.is_empty()));
            for (i, step) in steps.iter().enumerate() {
                assert!(!steps[i + 1..].contains(step));
            }
        }
    }

    #[test]
    fn describe_keeps_the_existing_chinese_message_and_adds_the_next_step() {
        let cases = [
            (
                CloudError::Offline,
                "离线模式下已禁用云端连接",
                "关闭离线模式后重试。",
            ),
            (
                CloudError::NotSignedIn,
                "请先运行 kiana login --device-code。",
                "运行 kiana login --device-code 登录。",
            ),
            (
                CloudError::SessionExpired,
                "设备登录已过期或被吊销，请运行 kiana login --device-code",
                "重新运行 kiana login --device-code。",
            ),
            (
                CloudError::Server { status: 500 },
                "云端请求失败（HTTP 500）",
                "服务端出错，请稍后重试；反复失败请检查服务地址。",
            ),
        ];
        for (error, message, next) in cases {
            assert_eq!(
                describe(Locale::Chinese, &error),
                format!("{message}\n{next}")
            );
        }
    }

    #[test]
    fn describe_uses_english_for_the_english_locale() {
        let text = describe(Locale::English, &CloudError::SessionExpired);
        assert!(text.starts_with("Device sign-in expired or was revoked."));
        assert!(text.ends_with("Run kiana login --device-code again."));
        assert_eq!(
            describe(Locale::English, &CloudError::Server { status: 500 }),
            "Cloud request failed (HTTP 500)\nThe service failed. Try again later; if it keeps failing, check the service address."
        );
    }

    #[test]
    fn describe_formats_server_corrupt_credentials_and_io() {
        assert_eq!(
            describe(Locale::Chinese, &CloudError::Server { status: 503 }),
            "云端请求失败（HTTP 503）\n服务端出错，请稍后重试；反复失败请检查服务地址。"
        );
        let corrupt = describe(
            Locale::Chinese,
            &CloudError::CorruptCredentials {
                path: "/tmp/x".into(),
                source: None,
            },
        );
        assert_eq!(
            corrupt,
            "设备凭据文件已损坏：/tmp/x\n删除该文件后重新运行 kiana login --device-code。"
        );
        let io = describe(
            Locale::Chinese,
            &CloudError::Io {
                context: "read",
                path: "/tmp/x".into(),
                source: io_error(),
            },
        );
        assert_eq!(io, "无法读取设备凭据文件：/tmp/x\n请检查目录权限后重试。");
    }

    #[test]
    fn io_display_is_chinese_and_never_leaks_the_raw_context() {
        for context in ["create_dir", "write", "remove", "read"] {
            let text = CloudError::Io {
                context,
                path: "/tmp/x".into(),
                source: io_error(),
            }
            .to_string();
            assert!(!text.contains(context), "{text}");
            assert!(text.contains("设备凭据"), "{text}");
            assert!(text.contains("/tmp/x"), "{text}");
        }
        for context in ["origin_create_dir", "origin_write", "origin_read"] {
            let text = CloudError::Io {
                context,
                path: "/tmp/x".into(),
                source: io_error(),
            }
            .to_string();
            assert!(!text.contains(context), "{text}");
            assert!(text.contains("账号服务地址"), "{text}");
            assert!(text.contains("/tmp/x"), "{text}");
        }
    }

    #[test]
    fn corrupt_credentials_keeps_the_json_source() {
        let source = serde_json::from_slice::<serde_json::Value>(b"{bad").unwrap_err();
        let error = CloudError::CorruptCredentials {
            path: "/tmp/x".into(),
            source: Some(source),
        };
        assert!(std::error::Error::source(&error).is_some());
    }

    #[test]
    fn describe_returns_a_caller_message_verbatim() {
        assert_eq!(
            describe(Locale::Chinese, &CloudError::Message("boom".into())),
            "boom"
        );
    }
}
