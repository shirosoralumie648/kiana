use super::{BASH_FLAGS, BashSessionError, BashSyntaxError};
use std::fmt::Write as _;
use std::io::{self, Write};
use std::process::{Command, Stdio};

/// Run Bash's parser with the script on stdin, without running startup scripts.
#[expect(
    clippy::disallowed_methods,
    reason = "kiana-env 不依赖 kiana-core；bash -n 语法检查需保留参数与输出语义"
)]
pub fn check_syntax(bash: &str, script: &str) -> Result<(), BashSessionError> {
    reject_nul(script)?;
    let mut child = Command::new(bash)
        .args(BASH_FLAGS)
        .arg("-n")
        .env_remove("BASH_ENV")
        .env_remove("ENV")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut stdin = child.stdin.take().expect("stdin was piped");
    let (output, written) = std::thread::scope(|scope| {
        let writer = std::thread::Builder::new()
            .spawn_scoped(scope, move || stdin.write_all(script.as_bytes()));
        // Even if creation of the helper thread fails, wait for the parser to reap it.
        let output = child.wait_with_output()?;
        let written = writer?
            .join()
            .map_err(|_| io::Error::other("Bash syntax writer panicked"))?;
        Ok::<_, io::Error>((output, written))
    })?;
    if !output.status.success() {
        return Err(BashSessionError::Syntax(BashSyntaxError {
            exit_code: output.status.code(),
            diagnostic: String::from_utf8_lossy(&output.stderr).into_owned(),
        }));
    }
    written?;
    Ok(())
}

pub(super) fn reject_nul(script: &str) -> Result<(), BashSessionError> {
    if script.contains('\0') {
        return Err(BashSessionError::Syntax(BashSyntaxError {
            exit_code: None,
            diagnostic: "NUL bytes cannot be represented in a Bash command".into(),
        }));
    }
    Ok(())
}

pub(super) fn encode_script(script: &str) -> String {
    let mut encoded = String::from("builtin eval -- ");
    // Even with four bytes for each octal escape, stay below POSIX's 255-byte canonical minimum.
    for (index, chunk) in script.as_bytes().chunks(48).enumerate() {
        if index != 0 {
            encoded.push_str("\\\n");
        }
        encoded.push_str("$'");
        for &byte in chunk {
            if (b' '..=b'~').contains(&byte) && !matches!(byte, b'\'' | b'\\') {
                encoded.push(char::from(byte));
            } else {
                write!(&mut encoded, "\\{byte:03o}").expect("formatting into a string");
            }
        }
        encoded.push('\'');
    }
    encoded.push('\n');
    encoded
}
