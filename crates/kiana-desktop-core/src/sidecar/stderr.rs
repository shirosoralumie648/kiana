//! Captures a bounded, sanitized stderr tail for sidecar failure diagnostics.

use std::sync::{Arc, Mutex, PoisonError};

use kiana_core::redact::{redact, strip_controls};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio_util::sync::CancellationToken;

/// Maximum number of captured stderr bytes retained for diagnostics.
pub const STDERR_TAIL_BYTES: usize = 16 * 1024;
const SAMPLE_BYTES: usize = 2 * 1024;
const RAW_SAMPLE_BYTES: usize = 2 * STDERR_TAIL_BYTES;
const LINE_TRUNCATED: &str = " [... stderr line truncated ...] ";
const HISTORY_TRUNCATED: &str = "[... older stderr lines omitted ...]\n";
const PEM_BEGIN: &[u8] = b"-----BEGIN ";
const PEM_LABEL: &[u8] = b"PRIVATE KEY-----";
const PEM_HEADER_BYTES: usize = 64;

pub(super) async fn collect_stderr(
    mut stderr: impl AsyncRead + Unpin,
    diagnostics: Arc<Mutex<String>>,
    secrets: Vec<String>,
    cancel: CancellationToken,
) {
    let secrets: Vec<_> = secrets.iter().map(String::as_str).collect();
    let mut bytes = [0; 4096];
    let mut line = CapturedLine::default();
    let mut private_key = false;
    loop {
        let count = tokio::select! {
            biased;
            () = cancel.cancelled() => return,
            count = stderr.read(&mut bytes) => match count {
                Ok(count) => count,
                Err(_) => return,
            }
        };
        if count == 0 {
            if !line.head.is_empty() {
                line.publish(&diagnostics, &secrets, &mut private_key);
            }
            return;
        }
        for segment in bytes[..count].split_inclusive(|byte| *byte == b'\n') {
            if let Some(end) = segment.strip_suffix(b"\n") {
                line.extend(end);
                line.publish(&diagnostics, &secrets, &mut private_key);
                line.clear();
            } else {
                line.extend(segment);
            }
        }
    }
}

#[derive(Default)]
struct CapturedLine {
    head: Vec<u8>,
    tail: Vec<u8>,
    omitted_middle: bool,
    omitted_credential_syntax: bool,
    omitted_pem_start: bool,
    omitted_at_sign: bool,
}

impl CapturedLine {
    fn extend(&mut self, bytes: &[u8]) {
        let head_len = (RAW_SAMPLE_BYTES - self.head.len()).min(bytes.len());
        let (head, tail) = bytes.split_at(head_len);
        self.head.extend_from_slice(head);
        self.tail.extend_from_slice(tail);
        let excess = self.tail.len().saturating_sub(RAW_SAMPLE_BYTES);
        self.omitted_middle |= excess > 0;
        if excess > 0 {
            // Include the bytes immediately after the discarded region to detect split markers.
            let boundary = excess + PEM_HEADER_BYTES - 1;
            let probe = &self.tail[..boundary];
            self.omitted_pem_start |= probe.windows(PEM_HEADER_BYTES).any(|window| {
                window.starts_with(PEM_BEGIN)
                    && window
                        .windows(PEM_LABEL.len())
                        .any(|label| label == PEM_LABEL)
            });
            self.omitted_at_sign |= self.tail[..excess].contains(&b'@');
            if !self.omitted_credential_syntax {
                let probe = String::from_utf8_lossy(probe);
                self.omitted_credential_syntax =
                    redact(&probe, &[]) != probe || incomplete_url(&probe);
            }
        }
        self.tail.drain(..excess);
    }

    fn publish(&mut self, diagnostics: &Mutex<String>, secrets: &[&str], private_key: &mut bool) {
        if !self.omitted_middle {
            self.head.extend_from_slice(&self.tail);
            let raw = String::from_utf8_lossy(&self.head);
            if let Some(clean) = sanitize(&raw, secrets, private_key) {
                if self.head.len() >= STDERR_TAIL_BYTES || clean.len() >= STDERR_TAIL_BYTES {
                    append(diagnostics, &shorten(&clean));
                } else {
                    append(diagnostics, &clean);
                }
            }
            return;
        }

        let raw_head = String::from_utf8_lossy(&self.head);
        let raw_tail = String::from_utf8_lossy(&self.tail);
        let raw_head = raw_head.trim_end_matches('\u{fffd}');
        let raw_tail = raw_tail.trim_start_matches('\u{fffd}');
        let has_long_secret = secrets
            .iter()
            .any(|secret| secret.len() > RAW_SAMPLE_BYTES - SAMPLE_BYTES);
        if self.omitted_credential_syntax
            || self.omitted_pem_start
            || self.omitted_at_sign && incomplete_url(raw_head)
            || has_long_secret
        {
            // A credential or quoted value may have started in the omitted text.
            let head = raw_head
                .rsplit_once(char::is_whitespace)
                .map_or("", |(head, _)| head);
            if let Some(clean) = sanitize(head, secrets, private_key) {
                // A supplied secret that spans the gap can overlap either excerpt.
                let head = if has_long_secret { "" } else { &clean };
                append(diagnostics, &summary(head, ""));
            }
            *private_key |= self.omitted_pem_start;
            if *private_key {
                let _ = sanitize(raw_tail, secrets, private_key);
            }
        } else {
            // Redact across the gap so a token or URI with an omitted middle stays protected.
            let mut joined = raw_head.to_owned();
            joined.push_str(raw_tail);
            if let Some(clean) = sanitize(&joined, secrets, private_key) {
                append(diagnostics, &shorten(&clean));
            }
        }
    }

    fn clear(&mut self) {
        self.head.clear();
        self.tail.clear();
        self.omitted_middle = false;
        self.omitted_credential_syntax = false;
        self.omitted_pem_start = false;
        self.omitted_at_sign = false;
    }
}

fn incomplete_url(text: &str) -> bool {
    text.rsplit_once("://").is_some_and(|(_, authority)| {
        !authority.chars().any(|ch| {
            ch.is_whitespace() || matches!(ch, '@' | '/' | '\\' | '?' | '#' | '"' | '<' | '>')
        })
    })
}

fn sanitize(raw: &str, secrets: &[&str], private_key: &mut bool) -> Option<String> {
    let stripped = strip_controls(raw);
    if *private_key {
        let ended = stripped
            .split_once("-----END ")
            .is_some_and(|(_, tail)| tail.contains("PRIVATE KEY-----"));
        *private_key = !ended;
        return None;
    }
    if let Some((_, key)) = stripped.split_once("-----BEGIN ") {
        *private_key = key.contains("PRIVATE KEY-----") && !key.contains("-----END ");
    }
    Some(redact(raw, secrets))
}

fn summary(head: &str, tail: &str) -> String {
    let head_end = head.floor_char_boundary(SAMPLE_BYTES);
    let tail_start = tail.ceil_char_boundary(tail.len().saturating_sub(SAMPLE_BYTES));
    format!(
        "{}{LINE_TRUNCATED}{}",
        &head[..head_end],
        &tail[tail_start..]
    )
}

fn shorten(line: &str) -> String {
    let (head, tail) = line.split_at(line.floor_char_boundary(SAMPLE_BYTES));
    summary(head, tail)
}

fn append(diagnostics: &Mutex<String>, line: &str) {
    let mut tail = diagnostics.lock().unwrap_or_else(PoisonError::into_inner);
    tail.push_str(line);
    tail.push('\n');
    if tail.len() <= STDERR_TAIL_BYTES {
        return;
    }
    let marker = if line.len() < STDERR_TAIL_BYTES - HISTORY_TRUNCATED.len() {
        HISTORY_TRUNCATED
    } else {
        ""
    };
    let excess = tail.len() + marker.len() - STDERR_TAIL_BYTES;
    // Align the retained tail to a record boundary, which is also a UTF-8 boundary.
    let offset = tail.as_bytes()[excess - 1..]
        .iter()
        .position(|byte| *byte == b'\n')
        .expect("stderr records end with a newline");
    tail.drain(..excess + offset);
    tail.insert_str(0, marker);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn keeps_utf8_head_and_tail_of_overlong_crash_lines() {
        let diagnostics = Arc::new(Mutex::new(String::new()));
        let input = format!(
            "CRASH 头部 token=example-secret，请排查 {} 尾部\n最后一行{}文件末尾",
            "堆".repeat(8000),
            "栈".repeat(24000),
        );
        collect_stderr(
            input.as_bytes(),
            diagnostics.clone(),
            vec![],
            CancellationToken::new(),
        )
        .await;
        let tail = diagnostics.lock().unwrap();
        assert!(tail.len() <= STDERR_TAIL_BYTES);
        assert!(tail.starts_with("CRASH 头部 [redacted]，请排查 "));
        assert!(tail.contains(" 尾部\n最后一行栈"));
        assert!(tail.ends_with("栈文件末尾\n"));
        assert_eq!(tail.matches(LINE_TRUNCATED.trim()).count(), 2);
        assert!(!tail.contains('\u{fffd}'));
    }

    #[tokio::test]
    async fn oversized_credential_fragments_stay_redacted() {
        let diagnostics = Arc::new(Mutex::new(String::new()));
        let input = format!(
            "PROXY http://proxy-user:proxy-pass{}@example.test:8080 failed\n{} -----BEGIN PRIVATE KEY----- {}\nprivate-key-body\n-----END PRIVATE KEY-----\nfinished\n",
            "x".repeat(85000),
            "a".repeat(RAW_SAMPLE_BYTES),
            "b".repeat(RAW_SAMPLE_BYTES),
        );
        collect_stderr(
            input.as_bytes(),
            diagnostics.clone(),
            vec![],
            CancellationToken::new(),
        )
        .await;
        let tail = diagnostics.lock().unwrap();
        assert!(tail.starts_with("PROXY http://[redacted]@example.test:8080 failed"));
        assert!(!tail.contains("proxy-user"));
        assert!(!tail.contains("proxy-pass"));
        assert!(!tail.contains("private-key-body"));
        assert!(tail.ends_with("finished\n"));
    }

    #[tokio::test]
    async fn oversized_json_keeps_both_diagnostic_ends() {
        let diagnostics = Arc::new(Mutex::new(String::new()));
        let input = format!(
            "{{\"error\":\"崩溃起因\",\"stack\":[{}{{}}],\"last_frame\":\"栈尾\"}}",
            r#"{"component_id":"network-worker"},"#.repeat(2300),
        );
        collect_stderr(
            input.as_bytes(),
            diagnostics.clone(),
            vec![],
            CancellationToken::new(),
        )
        .await;
        let tail = diagnostics.lock().unwrap();
        assert!(tail.starts_with(r#"{"error":"崩溃起因""#));
        assert!(tail.contains(LINE_TRUNCATED));
        assert!(tail.ends_with("\"last_frame\":\"栈尾\"}\n"));
    }

    #[tokio::test]
    async fn a_supplied_secret_spanning_the_gap_hides_both_excerpts() {
        let diagnostics = Arc::new(Mutex::new(String::new()));
        let secret = format!("private prefix {} private suffix", "x".repeat(85000));
        let input = format!("unexpected diagnostic: {secret}\nfinished\n");
        collect_stderr(
            input.as_bytes(),
            diagnostics.clone(),
            vec![secret],
            CancellationToken::new(),
        )
        .await;
        let tail = diagnostics.lock().unwrap();
        assert_eq!(*tail, format!("{LINE_TRUNCATED}\nfinished\n"));
    }

    #[tokio::test]
    async fn eviction_starts_at_a_complete_record() {
        let diagnostics = Arc::new(Mutex::new(String::new()));
        let mut input = String::new();
        for _ in 0..40 {
            input.push_str("WARN ");
            input.push_str(&"日志".repeat(110));
            input.push('\n');
        }
        input.push_str("ERROR final record\n");
        collect_stderr(
            input.as_bytes(),
            diagnostics.clone(),
            vec![],
            CancellationToken::new(),
        )
        .await;
        let tail = diagnostics.lock().unwrap();
        assert!(tail.len() <= STDERR_TAIL_BYTES);
        assert!(tail.starts_with(&format!("{HISTORY_TRUNCATED}WARN 日志")));
        assert!(tail.ends_with("ERROR final record\n"));
    }
}
