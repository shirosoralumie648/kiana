use std::fmt;
use std::path::PathBuf;

/// Why Linux bubblewrap discovery or its namespace check failed.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum BwrapProbeFailure {
    NotInstalled,
    OverrideNotFound,
    RejectedByTrustCheck,
    MissingProbeProgram,
    SpawnFailed(String),
    ObservationFailed(String),
    UserNamespaceDenied,
    AppArmorRestricted,
    SeccompDenied,
    UnsuccessfulExit,
    TimedOut,
}

impl fmt::Display for BwrapProbeFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotInstalled => formatter.write_str("bubblewrap executable was not found in PATH"),
            Self::OverrideNotFound => formatter.write_str("configured bubblewrap executable was not found; use an installed absolute path"),
            Self::RejectedByTrustCheck => formatter.write_str(
                "bubblewrap executable was rejected by the trust check (use an executable outside the working directory and writable roots, with trusted path components)",
            ),
            Self::MissingProbeProgram => formatter.write_str("no trusted true executable for the bubblewrap probe"),
            Self::SpawnFailed(reason) => write!(formatter, "could not start the bubblewrap probe: {reason}"),
            Self::ObservationFailed(reason) => write!(formatter, "could not observe the bubblewrap probe: {reason}"),
            Self::UserNamespaceDenied => formatter.write_str("bubblewrap cannot create a user namespace"),
            Self::AppArmorRestricted => formatter.write_str("AppArmor blocked bubblewrap namespace setup"),
            Self::SeccompDenied => formatter.write_str("bubblewrap could not install its seccomp filter"),
            Self::UnsuccessfulExit => formatter.write_str("bubblewrap namespace/seccomp probe failed"),
            Self::TimedOut => formatter.write_str("bubblewrap namespace/seccomp probe timed out"),
        }
    }
}

/// Structured evidence from a failed bubblewrap discovery or runtime probe.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BwrapProbeDiagnostic {
    pub path: Option<PathBuf>,
    pub failure: BwrapProbeFailure,
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
    /// Captured stderr, decoded as UTF-8 with replacement for invalid bytes.
    pub stderr: String,
    pub stderr_truncated: bool,
}

impl fmt::Display for BwrapProbeDiagnostic {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.failure)?;
        if let Some(path) = &self.path {
            write!(formatter, " ({:?})", path)?;
        }
        if let Some(code) = self.exit_code {
            write!(formatter, "; exit code {code}")?;
        }
        if let Some(signal) = self.signal {
            write!(formatter, "; signal {signal}")?;
        }
        if !self.stderr.is_empty() {
            write!(formatter, "; stderr: {:?}", self.stderr.trim_end())?;
        }
        if self.stderr_truncated {
            formatter.write_str(" [truncated]")?;
        }
        Ok(())
    }
}
