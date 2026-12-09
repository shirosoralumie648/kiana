//! Shared primitives for stateful shell execution.
//!
//! [`bash_session`] provides the persistent Bash session, startup configuration,
//! and syntax checking. It recognizes completion and exit status through shell
//! prompt markers and exposes output through the calling transport.
//!
//! The caller launches and owns the PTY. The `kiana-env` binary owns the remote
//! daemon handshake, request dispatch, process control, and file operations.

pub mod bash_session;
