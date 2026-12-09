//! Public exports for connection, execution, deployment, and remote resources.
//!
//! The exports include the original TypeScript API and Rust-specific deployment and sandbox
//! types. Protocol helpers such as `Json` remain available at their module paths.

pub use crate::remote::connection::{
    Connection, ConnectionOptions, RemoteError, RemoteInfo, Reply, RequestOptions,
    is_connection_lost, node_platform,
};
pub use crate::remote::deployment::{
    Deployment, DeploymentKind, DeploymentLifecycleEvent, DeploymentLifecycleHook, SshDeployment,
};
pub use crate::remote::list_files::{LocalExecutionEnv, LocalExecutionEnvOptions};
pub use crate::remote::remote_env::{
    RemoteExecutionEnv, RemoteExecutionEnvConfig, RemoteExecutionEnvOptions, RemoteSandboxPolicy,
};
pub use crate::remote::ssh::{
    HostKeyChangedError, HostKeyUnknownError, RemotePlatform, SshConnectOptions, SshError,
    SshFailure, SshOperationControl, SshProgress, SshProgressCallback, SshProgressStage, SshTarget,
    accept_host_key, connect_ssh, deploy_daemon, deploy_daemon_with_control, detect_platform,
    detect_platform_with_control, forget_host_key, local_daemon, packaged_daemon, scan_host_key,
    ssh_arguments, ssh_connection,
};
pub use crate::remote::terminal::{
    RemoteTerminal, TerminalForeground, TerminalOptions, open_terminal,
};
pub use crate::remote::watch::{RemoteWatchOptions, RemoteWatcher};
