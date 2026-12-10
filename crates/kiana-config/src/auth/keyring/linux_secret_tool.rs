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
    Err(exit_failure(&output))
}

fn missing(output: &Output) -> bool {
    output.status.code() == Some(1) && output.stderr.is_empty() && output.stdout.is_empty()
}

fn exit_failure(output: &Output) -> KeyringError {
    // A live but locked service may still hold credentials. Keep this distinct from
    // an unavailable service so auto storage cannot report a successful deletion.
    let stderr = String::from_utf8_lossy(&output.stderr).to_ascii_lowercase();
    let locked = stderr.lines().any(|line| {
        let words = || line.split(|c: char| !c.is_ascii_alphabetic());
        line.contains("org.freedesktop.secret.error.islocked")
            || line.contains("cannot unlock")
            || line.contains("failed to unlock")
            || line.contains("unable to unlock")
            || (words().any(|word| matches!(word, "collection" | "keyring" | "prompt"))
                && words().any(|word| word == "locked"))
            || (words().any(|word| word == "prompt")
                && words().any(|word| matches!(word, "dismissed" | "cancelled" | "canceled")))
    });
    if locked {
        KeyringError::Locked
    } else {
        KeyringError::exit_failure(output)
    }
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
            Err(exit_failure(&output))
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
            Err(exit_failure(&output))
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
    fn failed_output(stderr: &str) -> Output {
        use std::os::unix::process::ExitStatusExt;

        Output {
            status: std::process::ExitStatus::from_raw(1 << 8),
            stdout: Vec::new(),
            stderr: stderr.as_bytes().to_vec(),
        }
    }

    #[cfg(unix)]
    #[test]
    fn lookup_distinguishes_missing_unavailable_and_locked() {
        assert_eq!(lookup_result(failed_output("")), Ok(None));
        assert_eq!(
            lookup_result(failed_output("secret-tool: Cannot connect to D-Bus"))
                .unwrap_err()
                .code(),
            "keyring_unavailable"
        );
        for stderr in [
            "secret-tool: The collection is locked",
            "secret-tool: Cannot search a locked keyring",
            "GDBus.Error:org.freedesktop.Secret.Error.IsLocked: error",
            "secret-tool: Cannot unlock the login collection",
            "secret-tool: The unlock prompt was dismissed",
            "secret-tool: The keyring prompt is locked",
        ] {
            let output = failed_output(stderr);
            assert_eq!(exit_failure(&output), KeyringError::Locked, "{stderr}");
            assert_eq!(lookup_result(output), Err(KeyringError::Locked), "{stderr}");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn locked_secret_tool_prevents_auto_delete_from_changing_plaintext() {
        use std::sync::Arc;

        use kiana_ai::auth::types::CredentialStore;

        struct LockedSecretTool;

        #[async_trait]
        impl KeyringBackend for LockedSecretTool {
            fn name(&self) -> &str {
                "secret-tool"
            }

            async fn get(&self, _: &KeyringKey) -> Result<Option<String>, KeyringError> {
                lookup_result(failed_output(
                    "secret-tool: The unlock prompt was dismissed",
                ))
            }

            async fn set(&self, _: &KeyringKey, _: &str) -> Result<(), KeyringError> {
                panic!("the locked snapshot must stop deletion before a write")
            }

            async fn delete(&self, _: &KeyringKey) -> Result<(), KeyringError> {
                panic!("the locked snapshot must stop deletion before a clear")
            }
        }

        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("auth.json");
        let original = r#"{"test-provider":{"type":"api_key","key":"fixture"}}"#;
        std::fs::write(&path, original).unwrap();
        let storage =
            super::super::AutoAuthStorage::new(path.to_str().unwrap(), Arc::new(LockedSecretTool));

        let error = storage
            .delete("test-provider", Default::default())
            .await
            .unwrap_err();

        assert_eq!(error.error_code.as_deref(), Some("keyring_locked"));
        assert_eq!(std::fs::read_to_string(path).unwrap(), original);
    }
}
