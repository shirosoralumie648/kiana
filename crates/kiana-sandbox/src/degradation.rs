use std::path::PathBuf;

use crate::{BwrapProbeDiagnostic, BwrapProbeFailure, SandboxType};

/// 自动降级到 Landlock 时的结构化描述。
///
/// 自动选择发现 bubblewrap 不可用但 Landlock 可用时，上层可通过
/// [`crate::SandboxManager::degradation`] 取得事件数据。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SandboxDegradation {
    /// 策略名称（`read-only` / `workspace-write`）。
    pub policy: &'static str,
    /// 本来应使用的后端。
    pub expected: SandboxType,
    /// 实际使用的后端。
    pub actual: SandboxType,
    /// 在 Landlock 下不再受只读保护的子路径（通常是 `.git` / `.kiana`）。
    ///
    /// 对没有可写根的策略（`read-only`）为空。
    pub unprotected_subpaths: Vec<PathBuf>,
}

impl SandboxDegradation {
    /// 稳定事件名，供上层写入日志/会话事件时匹配。
    pub const EVENT_NAME: &'static str = "sandbox_degraded";

    /// 供上层呈现的人类可读摘要。
    pub fn message(&self) -> String {
        let protection = if self.unprotected_subpaths.is_empty() {
            "the host mount and PID namespaces are shared".to_string()
        } else {
            format!(
                "the host mount and PID namespaces are shared; these protected subpaths are no longer read-only inside writable roots: {}",
                self.unprotected_subpaths
                    .iter()
                    .map(|path| format!("`{}`", path.display()))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        format!(
            "sandbox degraded: `{}` is unavailable. Using `{}` for `{}`. {protection}. \
             Run `kiana doctor` to check bubblewrap. If it is missing, {BUBBLEWRAP_INSTALL_HINT}.",
            self.expected.as_str(),
            self.actual.as_str(),
            self.policy,
        )
    }
}

const BUBBLEWRAP_INSTALL_HINT: &str = "install it with your package manager \
    (Debian/Ubuntu: apt install bubblewrap, Fedora: dnf install bubblewrap, Arch: pacman -S bubblewrap)";
pub(crate) const BUBBLEWRAP_REPAIR_HINT: &str =
    "Run `kiana doctor` to check user namespace and sandbox backend support, then retry.";

pub(crate) fn bubblewrap_guidance(diagnostic: Option<&BwrapProbeDiagnostic>) -> String {
    match diagnostic {
        Some(diagnostic) if diagnostic.failure == BwrapProbeFailure::NotInstalled => {
            format!("{diagnostic}. To restore bubblewrap, {BUBBLEWRAP_INSTALL_HINT}.")
        }
        Some(diagnostic) => format!("{diagnostic}. {BUBBLEWRAP_REPAIR_HINT}"),
        None => format!(
            "bubblewrap is unavailable. If it is missing, {BUBBLEWRAP_INSTALL_HINT}. \
             {BUBBLEWRAP_REPAIR_HINT}"
        ),
    }
}

pub(crate) fn no_backend_guidance(diagnostic: Option<&BwrapProbeDiagnostic>) -> String {
    format!(
        "{} Landlock is unavailable for this policy on the current kernel. \
         For trusted commands only, `kiana --no-sandbox` runs without filesystem or network isolation.",
        bubblewrap_guidance(diagnostic)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn degradation_message_explains_the_protection_gap() {
        let degradation = SandboxDegradation {
            policy: "workspace-write",
            expected: SandboxType::LinuxBubblewrap,
            actual: SandboxType::LinuxLandlock,
            unprotected_subpaths: vec![
                PathBuf::from("/workspace/.git"),
                PathBuf::from("/workspace/.kiana"),
            ],
        };
        let message = degradation.message();
        assert!(message.contains("sandbox degraded"), "{message}");
        assert!(
            message.contains("linux-bubblewrap") && message.contains("linux-landlock"),
            "{message}"
        );
        assert!(
            message.contains("/workspace/.git") && message.contains("/workspace/.kiana"),
            "{message}"
        );
        assert!(message.contains("no longer read-only"), "{message}");
        assert!(message.contains("kiana doctor"), "{message}");
        assert!(!message.contains("KIANA_SANDBOX"), "{message}");
        assert_eq!(SandboxDegradation::EVENT_NAME, "sandbox_degraded");
    }

    #[test]
    fn degradation_message_without_subpaths_describes_weaker_isolation() {
        let degradation = SandboxDegradation {
            policy: "read-only",
            expected: SandboxType::LinuxBubblewrap,
            actual: SandboxType::LinuxLandlock,
            unprotected_subpaths: Vec::new(),
        };
        let message = degradation.message();
        assert!(message.contains("sandbox degraded"), "{message}");
        assert!(message.contains("namespaces are shared"), "{message}");
    }

    #[test]
    fn no_backend_guidance_is_actionable() {
        let guidance = no_backend_guidance(None);
        for needle in [
            "apt install bubblewrap",
            "dnf install bubblewrap",
            "pacman -S bubblewrap",
            "kiana --no-sandbox",
            "isolation",
        ] {
            assert!(
                guidance.contains(needle),
                "missing {needle:?} in {guidance}"
            );
        }
        assert!(!guidance.contains("KIANA_SANDBOX"), "{guidance}");
        assert!(!guidance.contains("try landlock"), "{guidance}");
    }
}
