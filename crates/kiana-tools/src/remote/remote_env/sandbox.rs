//! Remote command sandbox negotiation.

use serde_json::{Value, json};

use super::{RemoteExecutionEnv, RemoteExecutionEnvOptions, RemoteInfo};

/// Sandbox requested for commands executed by a compatible remote daemon.
///
/// The policy applies to `exec` RPCs. Roots and protected paths use the remote
/// machine's path syntax.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteSandboxPolicy {
    /// Absolute directories the command may write to. Empty means no writable roots.
    pub writable_roots: Vec<String>,
    /// Absolute protected paths inside writable roots.
    pub read_only_subpaths: Vec<String>,
    /// Whether to block network access for the command.
    pub deny_network: bool,
    /// Reject execution if the daemon cannot enforce this policy.
    pub fail_closed: bool,
}

impl Default for RemoteSandboxPolicy {
    fn default() -> Self {
        Self {
            writable_roots: Vec::new(),
            read_only_subpaths: Vec::new(),
            deny_network: false,
            fail_closed: true,
        }
    }
}

impl RemoteSandboxPolicy {
    /// A daemon advertising this `hello.features` entry implements the complete
    /// `exec.sandbox` contract and rejects strict policies it cannot enforce.
    pub const FEATURE: &str = "sandbox.exec.v1";

    pub(super) fn wire_value(&self) -> Value {
        json!({
            "writableRoots": self.writable_roots,
            "readOnlySubpaths": self.read_only_subpaths,
            "denyNetwork": self.deny_network,
            "failClosed": self.fail_closed,
        })
    }
}

impl RemoteInfo {
    /// Whether the daemon advertises support for the remote `exec` sandbox.
    pub fn supports_exec_sandbox(&self) -> bool {
        self.features.as_ref().is_some_and(|features| {
            features
                .iter()
                .any(|feature| feature == RemoteSandboxPolicy::FEATURE)
        })
    }
}

/// Remote execution options with an optional command sandbox policy.
#[derive(Clone)]
pub struct RemoteExecutionEnvConfig {
    /// Connection, working directory and shell options.
    pub options: RemoteExecutionEnvOptions,
    /// Sandbox for commands. An unsupported daemon can run a command only when
    /// the policy is absent or explicitly allows fallback.
    pub sandbox_policy: Option<RemoteSandboxPolicy>,
}

impl RemoteExecutionEnvConfig {
    /// Create the environment without starting the daemon.
    pub fn build(self) -> RemoteExecutionEnv {
        let mut env = RemoteExecutionEnv::new(self.options);
        env.sandbox_policy = self.sandbox_policy;
        env
    }
}
