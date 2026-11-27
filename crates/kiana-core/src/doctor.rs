//! `kiana doctor` 的共享结果类型，供 coding-agent CLI 与 interactive 斜杠命令复用。
//!
//! 本模块独立于 [`crate::diagnostics`] 的 `ResourceCollision` 与 `ResourceDiagnostic`
//! 冻结序列化契约。

/// 检查结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckStatus {
    /// 通过。
    Ok,
    /// 可用，但存在风险或用户尚未配置。
    Warn,
    /// 按当前配置运行会失败。
    Fail,
}

impl CheckStatus {
    /// 报告里显示的稳定词。
    pub fn label(self) -> &'static str {
        match self {
            CheckStatus::Ok => "OK",
            CheckStatus::Warn => "WARN",
            CheckStatus::Fail => "FAIL",
        }
    }

    pub fn json_label(self) -> &'static str {
        match self {
            CheckStatus::Ok => "ok",
            CheckStatus::Warn => "warn",
            CheckStatus::Fail => "fail",
        }
    }

    /// 行首前缀，宽度固定为 7 列，保证后续列对齐。
    pub fn prefix(self) -> &'static str {
        match self {
            CheckStatus::Ok => "[OK]   ",
            CheckStatus::Warn => "[WARN] ",
            CheckStatus::Fail => "[FAIL] ",
        }
    }
}

/// 一项检查。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    /// 稳定的检查名（用于脚本/文档引用，不随文案改）。
    pub name: &'static str,
    /// 结果。
    pub status: CheckStatus,
    /// 一行详情。
    pub detail: String,
    /// 一行建议；`WARN`/`FAIL` 必须有。
    pub hint: Option<String>,
}

impl Check {
    /// 构造一个通过项。
    pub fn ok(name: &'static str, detail: impl Into<String>) -> Self {
        Self {
            name,
            status: CheckStatus::Ok,
            detail: detail.into(),
            hint: None,
        }
    }

    /// 构造一个告警项。
    pub fn warn(name: &'static str, detail: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            name,
            status: CheckStatus::Warn,
            detail: detail.into(),
            hint: Some(hint.into()),
        }
    }

    /// 构造一个失败项。
    pub fn fail(name: &'static str, detail: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            name,
            status: CheckStatus::Fail,
            detail: detail.into(),
            hint: Some(hint.into()),
        }
    }
}

/// 结果计数。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    /// `OK` 数量。
    pub ok: usize,
    /// `WARN` 数量。
    pub warn: usize,
    /// `FAIL` 数量。
    pub fail: usize,
}

/// 统计各项结果。
pub fn summarize(checks: &[Check]) -> Summary {
    let mut summary = Summary::default();
    for check in checks {
        match check.status {
            CheckStatus::Ok => summary.ok += 1,
            CheckStatus::Warn => summary.warn += 1,
            CheckStatus::Fail => summary.fail += 1,
        }
    }
    summary
}

/// 由检查结果决定退出码：只有 `FAIL` 返回 1。
pub fn exit_code(checks: &[Check]) -> i32 {
    i32::from(summary_has_failure(checks))
}

pub fn summary_has_failure(checks: &[Check]) -> bool {
    checks.iter().any(|check| check.status == CheckStatus::Fail)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_and_exit_code_follow_statuses() {
        let checks = [
            Check::ok("ok", "ready"),
            Check::warn("warn", "warning", "review"),
            Check::fail("fail", "failure", "fix"),
        ];

        assert_eq!(
            summarize(&checks),
            Summary {
                ok: 1,
                warn: 1,
                fail: 1,
            }
        );
        assert_eq!(exit_code(&checks), 1);
        assert_eq!(exit_code(&checks[..2]), 0);
    }
}
