use std::path::{Path, PathBuf};

use crate::seatbelt;
use crate::{BwrapProbeDiagnostic, SandboxBackend, SandboxError, SandboxPlatform, SandboxPolicy};
#[cfg(target_os = "linux")]
use crate::{bwrap, landlock};

/// 后端探测快照。可执行文件路径应为绝对路径。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SandboxProbe {
    pub platform: SandboxPlatform,
    pub bwrap: Option<PathBuf>,
    pub landlock_supported: bool,
    pub seatbelt: Option<PathBuf>,
}

/// 后端可用性以及此次 bubblewrap 探测的失败信息。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SandboxProbeReport {
    pub probe: SandboxProbe,
    pub bwrap_diagnostic: Option<BwrapProbeDiagnostic>,
}

/// 丢弃进程级探针缓存。下一次探测或新建 manager 会立即重新检查后端。
pub fn invalidate_probe_cache() {
    #[cfg(target_os = "linux")]
    bwrap::invalidate_probe_cache();
}

impl SandboxProbe {
    /// 探测宿主上可用于默认只读策略的后端。
    pub fn detect() -> Self {
        Self::detect_with_diagnostics().unwrap_or_default().probe
    }

    /// 探测默认只读策略所需的后端并保留失败诊断。
    pub fn detect_with_diagnostics() -> Result<SandboxProbeReport, SandboxError> {
        let policy = SandboxPolicy::read_only();
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let bwrap_path = std::env::var_os("KIANA_BWRAP").map(PathBuf::from);
        let report = Self::detect_for(SandboxBackend::Auto, &policy, &cwd, bwrap_path.as_deref())?;
        #[cfg(target_os = "linux")]
        let report = {
            let mut report = report;
            if report.probe.bwrap.is_some() {
                report.probe.landlock_supported = landlock::available(&policy);
            }
            report
        };
        Ok(report)
    }

    pub(crate) fn detect_for(
        backend: SandboxBackend,
        policy: &SandboxPolicy,
        cwd: &Path,
        bwrap_path: Option<&Path>,
    ) -> Result<SandboxProbeReport, SandboxError> {
        let mut report = SandboxProbeReport::default();
        let probe = &mut report.probe;
        match probe.platform {
            #[cfg(target_os = "linux")]
            SandboxPlatform::Linux => {
                bwrap::ensure_supported_wsl(policy)?;
                if matches!(backend, SandboxBackend::Auto | SandboxBackend::Bubblewrap) {
                    match bwrap::working_bwrap(policy, cwd, bwrap_path)? {
                        bwrap::BwrapDiscovery::Available(path) => probe.bwrap = Some(path),
                        bwrap::BwrapDiscovery::Unavailable(diagnostic) => {
                            report.bwrap_diagnostic = Some(diagnostic);
                        }
                    }
                }
                if backend == SandboxBackend::Landlock
                    || (backend == SandboxBackend::Auto && probe.bwrap.is_none())
                {
                    probe.landlock_supported = landlock::available(policy);
                }
            }
            SandboxPlatform::Macos
                if matches!(backend, SandboxBackend::Auto | SandboxBackend::Seatbelt) =>
            {
                probe.seatbelt = seatbelt::probe_seatbelt();
            }
            _ => {}
        }
        #[cfg(not(target_os = "linux"))]
        let _ = (policy, cwd, bwrap_path);
        Ok(report)
    }
}

impl Default for SandboxProbe {
    fn default() -> Self {
        Self {
            platform: SandboxPlatform::current(),
            bwrap: None,
            landlock_supported: false,
            seatbelt: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BwrapProbeFailure, SandboxManager};

    #[test]
    fn probe_failure_survives_backend_selection_and_reaches_launch_error() {
        let diagnostic = BwrapProbeDiagnostic {
            path: Some("/opt/bin/bwrap".into()),
            failure: BwrapProbeFailure::UserNamespaceDenied,
            exit_code: Some(17),
            signal: None,
            stderr: "fixture: user namespace blocked".into(),
            stderr_truncated: false,
        };
        for requested in [SandboxBackend::Auto, SandboxBackend::Bubblewrap] {
            let manager = SandboxManager::from_probe(
                SandboxPolicy::read_only(),
                "/workspace".into(),
                requested,
                SandboxProbe {
                    platform: SandboxPlatform::Linux,
                    bwrap: None,
                    landlock_supported: true,
                    seatbelt: None,
                },
                Some(diagnostic.clone()),
            );
            assert_eq!(manager.bwrap_probe_diagnostic(), Some(&diagnostic));
            if requested == SandboxBackend::Auto {
                assert!(manager.degradation().is_some());
            } else {
                let error = manager
                    .wrap_command("/bin/true", &[])
                    .unwrap_err()
                    .to_string();
                assert!(error.contains("fixture: user namespace blocked"), "{error}");
                assert!(error.contains("exit code 17"), "{error}");
            }
        }
    }
}
