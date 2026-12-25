//! Verify the daemon version is reported consistently by the CLI and relay.

use crate::common;

use common::{Daemon, hello};
use serde_json::Value;
use std::time::Duration;

#[test]
fn env_reports_the_build_version() {
    let expected = env!("KIANA_ENV_VERSION");
    assert!(!expected.is_empty());

    let mut daemon = Daemon::spawn_with_args(&["--version"]);
    assert_eq!(daemon.handshake(), format!("kiana-env {expected}\n"));
    daemon.close_stdin();
    let status = daemon.wait(Duration::from_secs(10));
    assert_eq!(status.code(), Some(0), "kiana-env --version exits 0");

    let mut daemon = Daemon::start(&[]);
    let handshake = daemon.handshake();
    assert!(handshake.starts_with("KIANA-ENV "), "{handshake:?}");
    let metadata = hello(&mut daemon);
    assert_eq!(metadata["version"], expected);
    assert_eq!(metadata["protocol"], Value::from(1));
}
