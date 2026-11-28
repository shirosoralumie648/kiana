//! macOS Keychain 的 `security` 适配。

use std::process::Output;

use async_trait::async_trait;

use super::KeyringKey;
use super::backend::{KeyringBackend, KeyringError, payload_from_stdout, run_command};

const STDIN_LINE_LIMIT: usize = 4096 - 64;

#[derive(Clone, Copy, Debug, Default)]
pub struct MacOsSecurity;

fn find_args(key: &KeyringKey) -> [&str; 6] {
    [
        "find-generic-password",
        "-a",
        key.account(),
        "-w",
        "-s",
        key.service(),
    ]
}

fn delete_args(key: &KeyringKey) -> [&str; 5] {
    [
        "delete-generic-password",
        "-a",
        key.account(),
        "-s",
        key.service(),
    ]
}

fn add_invocation<'a>(key: &'a KeyringKey, hex: &'a str) -> (Vec<&'a str>, Option<String>) {
    let account = key.account();
    let service = key.service();
    let command =
        format!("add-generic-password -U -a \"{account}\" -s \"{service}\" -X \"{hex}\"\n");
    if command.len() <= STDIN_LINE_LIMIT {
        (vec!["-i"], Some(command))
    } else {
        // 交互模式会截断长行，D2 的超长回退只向 argv 传十六进制。
        (
            vec![
                "add-generic-password",
                "-U",
                "-a",
                account,
                "-s",
                service,
                "-X",
                hex,
            ],
            None,
        )
    }
}

fn encode_hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8] = b"0123456789abcdef";
    let mut result = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        result.push(DIGITS[usize::from(byte >> 4)] as char);
        result.push(DIGITS[usize::from(byte & 0x0f)] as char);
    }
    result
}

fn decode_stdout(payload: &str) -> Result<String, KeyringError> {
    let payload = payload.trim();
    if payload.starts_with('{') {
        return Ok(payload.to_owned());
    }

    // security -w 会把含不可打印字节的密码输出为 hex，例如含 UTF-8 的整表 JSON。
    fn digit(byte: u8) -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            b'A'..=b'F' => Some(byte - b'A' + 10),
            _ => None,
        }
    }

    let (pairs, remainder) = payload.as_bytes().as_chunks::<2>();
    if payload.is_empty() || !remainder.is_empty() {
        return Err(KeyringError::BackendError(
            "Invalid keychain payload encoding".into(),
        ));
    }
    let decoded: Option<Vec<u8>> = pairs
        .iter()
        .map(|&[high, low]| Some(digit(high)? << 4 | digit(low)?))
        .collect();
    decoded
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .ok_or_else(|| KeyringError::BackendError("Invalid keychain payload encoding".into()))
}

fn missing(output: &Output) -> bool {
    output.status.code() == Some(44) // errSecItemNotFound (-25300)
}

fn failure(output: &Output) -> KeyringError {
    if output.status.code() == Some(36)
        || String::from_utf8_lossy(&output.stderr).contains("User interaction is not allowed")
    {
        KeyringError::Locked
    } else {
        KeyringError::exit_failure(output)
    }
}

#[async_trait]
impl KeyringBackend for MacOsSecurity {
    fn name(&self) -> &str {
        "security"
    }

    fn unavailable_hint(&self) -> &'static str {
        "Unlock your macOS keychain or set credentials.store=file."
    }

    async fn get(&self, key: &KeyringKey) -> Result<Option<String>, KeyringError> {
        let output = run_command(self.name(), &find_args(key), None).await?;
        if output.status.success() {
            Ok(Some(decode_stdout(&payload_from_stdout(output)?)?))
        } else if missing(&output) {
            Ok(None)
        } else {
            Err(failure(&output))
        }
    }

    async fn set(&self, key: &KeyringKey, payload: &str) -> Result<(), KeyringError> {
        let hex = encode_hex(payload.as_bytes());
        let (args, input) = add_invocation(key, &hex);
        let output = run_command(self.name(), &args, input.as_deref()).await?;
        if output.status.success() {
            Ok(())
        } else {
            Err(failure(&output))
        }
    }

    async fn delete(&self, key: &KeyringKey) -> Result<(), KeyringError> {
        let output = run_command(self.name(), &delete_args(key), None).await?;
        if output.status.success() || missing(&output) {
            Ok(())
        } else {
            Err(failure(&output))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_argv_and_stdin_follow_security_cli_contract() {
        let key = KeyringKey::new("Kiana-credentials-abcd1234", "tester");
        assert_eq!(
            find_args(&key),
            [
                "find-generic-password",
                "-a",
                "tester",
                "-w",
                "-s",
                key.service()
            ]
        );
        assert_eq!(
            delete_args(&key),
            [
                "delete-generic-password",
                "-a",
                "tester",
                "-s",
                key.service()
            ]
        );

        let (args, input) = add_invocation(&key, "7b7d");
        assert_eq!(args, ["-i"]);
        let input = input.unwrap();
        assert_eq!(
            input,
            "add-generic-password -U -a \"tester\" -s \"Kiana-credentials-abcd1234\" -X \"7b7d\"\n"
        );

        let hex = "ab".repeat((STDIN_LINE_LIMIT - input.len() + 4) / 2);
        let (args, command) = add_invocation(&key, &hex);
        assert_eq!(args, ["-i"]);
        assert_eq!(command.unwrap().len(), STDIN_LINE_LIMIT);
        let hex = hex + "ab";
        let (args, input) = add_invocation(&key, &hex);
        assert_eq!(
            args,
            [
                "add-generic-password",
                "-U",
                "-a",
                "tester",
                "-s",
                key.service(),
                "-X",
                &hex
            ]
        );
        assert!(input.is_none());
    }

    #[test]
    fn macos_decodes_both_security_stdout_formats() {
        assert_eq!(encode_hex("密".as_bytes()), "e5af86");
        assert_eq!(decode_stdout("  {}\n").unwrap(), "{}");
        assert_eq!(
            decode_stdout("7B2278223A22e5af86227d\n").unwrap(),
            r#"{"x":"密"}"#
        );
        for invalid in ["", "7b7", "xx", "ff"] {
            assert!(decode_stdout(invalid).is_err());
        }
    }

    #[cfg(unix)]
    #[test]
    fn macos_distinguishes_missing_locked_and_unavailable() {
        use std::os::unix::process::ExitStatusExt;

        let output = |code| Output {
            status: std::process::ExitStatus::from_raw(code << 8),
            stdout: Vec::new(),
            stderr: Vec::new(),
        };
        assert!(missing(&output(44)));
        assert!(!missing(&output(1)));
        assert_eq!(failure(&output(36)), KeyringError::Locked);
        assert_eq!(failure(&output(1)).code(), "keyring_unavailable");
    }
}
