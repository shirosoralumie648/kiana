//! Linux Secret Service 的 `secret-tool` 适配。

use std::process::Output;

use async_trait::async_trait;

use super::KeyringKey;
use super::backend::{KeyringBackend, KeyringError, payload_from_stdout, run_command};

#[derive(Clone, Copy, Debug, Default)]
pub struct LinuxSecretTool;

fn attributes(key: &KeyringKey) -> [&str; 4] {
    ["service", "kiana", "application", key.service()]
}

fn store_args(key: &KeyringKey) -> Vec<&str> {
    let mut args = vec!["store", "--label=Kiana credentials"];
    args.extend(attributes(key));
    args
}

fn lookup_result(output: Output) -> Result<Option<String>, KeyringError> {
    if output.status.success() {
        return payload_from_stdout(output).map(Some);
    }
    // libsecret 对空查询与 D-Bus 故障都返回 1，但只有后者会写诊断。
    if missing(&output) {
        return Ok(None);
    }
    Err(KeyringError::exit_failure(&output))
}

fn missing(output: &Output) -> bool {
    output.status.code() == Some(1) && output.stderr.is_empty() && output.stdout.is_empty()
}

#[async_trait]
impl KeyringBackend for LinuxSecretTool {
    fn name(&self) -> &str {
        "secret-tool"
    }

    fn unavailable_hint(&self) -> &'static str {
        "Install libsecret (secret-tool) and make a D-Bus session available, or set credentials.store=file."
    }

    async fn get(&self, key: &KeyringKey) -> Result<Option<String>, KeyringError> {
        let [service, kiana, application, key] = attributes(key);
        let output = run_command(
            self.name(),
            &["lookup", service, kiana, application, key],
            None,
        )
        .await?;
        lookup_result(output)
    }

    async fn set(&self, key: &KeyringKey, payload: &str) -> Result<(), KeyringError> {
        let output = run_command(self.name(), &store_args(key), Some(payload)).await?;
        if output.status.success() {
            Ok(())
        } else {
            Err(KeyringError::exit_failure(&output))
        }
    }

    async fn delete(&self, key: &KeyringKey) -> Result<(), KeyringError> {
        let [service, kiana, application, key] = attributes(key);
        let output = run_command(
            self.name(),
            &["clear", service, kiana, application, key],
            None,
        )
        .await?;
        if output.status.success() || missing(&output) {
            Ok(())
        } else {
            Err(KeyringError::exit_failure(&output))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_argv_has_label_and_key_attributes() {
        let key = KeyringKey::new("Kiana-credentials-abcd1234", "tester");
        assert_eq!(
            store_args(&key),
            [
                "store",
                "--label=Kiana credentials",
                "service",
                "kiana",
                "application",
                key.service()
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn lookup_distinguishes_a_missing_entry_from_a_dbus_failure() {
        use std::os::unix::process::ExitStatusExt;

        let mut output = Output {
            status: std::process::ExitStatus::from_raw(1 << 8),
            stdout: Vec::new(),
            stderr: Vec::new(),
        };
        assert_eq!(lookup_result(output.clone()), Ok(None));
        output.stderr = b"secret-tool: Cannot connect to D-Bus".to_vec();
        assert_eq!(
            lookup_result(output).unwrap_err().code(),
            "keyring_unavailable"
        );
    }
}
