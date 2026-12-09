use super::*;
use std::collections::VecDeque;

const TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Default)]
struct Terminal {
    reads: VecDeque<Option<Vec<u8>>>,
    writes: Vec<Vec<u8>>,
}

impl BashTransport for Terminal {
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.writes.push(bytes.to_vec());
        Ok(())
    }

    fn read(&mut self, buffer: &mut [u8], _: Duration) -> io::Result<usize> {
        let bytes = self
            .reads
            .pop_front()
            .flatten()
            .ok_or(io::ErrorKind::TimedOut)?;
        buffer[..bytes.len()].copy_from_slice(&bytes);
        Ok(bytes.len())
    }

    fn check_syntax(&mut self, _: &str, _: &str) -> Result<(), BashSessionError> {
        Ok(())
    }
}

fn prompts(config: &BashConfig) -> (Vec<u8>, Vec<u8>) {
    (
        render_prompt(config.prompt.split_once("${?}").unwrap().0),
        render_prompt(&config.continuation),
    )
}

fn enroll(config: BashConfig) -> BashSession<Terminal> {
    let (prefix, _) = prompts(&config);
    let mut transport = Terminal::default();
    transport
        .reads
        .push_back(Some([prefix.as_slice(), b"0:1\x1f"].concat()));
    transport
        .reads
        .push_back(Some([prefix.as_slice(), b"0:2\x1f"].concat()));
    BashSession::attach(config, transport, TIMEOUT).unwrap()
}

#[test]
fn isolates_session_markers_and_parses_only_complete_exit_statuses() {
    let config = BashConfig::new("bash");
    let (prefix, continuation) = prompts(&config);
    let (other, other_continuation) = prompts(&BashConfig::new("bash"));
    assert_ne!(prefix, other);
    assert_ne!(continuation, other_continuation);

    let mut session = enroll(config);
    session.start(":").unwrap();
    let split = prefix.len() - 2;
    let mut initial = [
        other.as_slice(),
        b"1:3\x1f",
        prefix.as_slice(),
        b"300:3\x1f",
    ]
    .concat();
    let unexpected = initial.clone();
    initial.extend_from_slice(&continuation);
    initial.extend_from_slice(&prefix[..split]);
    session.transport.reads.extend([
        Some(initial),
        Some([&prefix[split..], b"25"].concat()),
        Some(b"5:3\x1ftrailing".to_vec()),
    ]);
    let answer = session.wait(TIMEOUT).unwrap();
    assert_eq!(answer.exit_code, 255);
    assert_eq!(answer.output, unexpected);
    assert_eq!(session.pending, b"trailing");
}

#[test]
fn receives_interactive_markers_across_chunks_and_preserves_bytes_after_them() {
    let config = BashConfig::new("bash");
    let (prefix, _) = prompts(&config);
    let mut session = enroll(config);
    session.start(":").unwrap();
    session.transport.reads.extend([
        Some(b"before<mar".to_vec()),
        Some([b"ker>after", prefix.as_slice(), b"7:3\x1f"].concat()),
    ]);
    assert_eq!(
        session.expect(b"<marker>", TIMEOUT).unwrap(),
        BashEvent::Expected(b"before".to_vec())
    );
    assert_eq!(
        session.wait(TIMEOUT).unwrap(),
        BashOutput {
            output: b"after".to_vec(),
            exit_code: 7
        }
    );
}

#[test]
fn retries_interrupt_before_stopping_and_killing_the_job() {
    let config = BashConfig::new("bash");
    let (prefix, _) = prompts(&config);
    let mut session = enroll(config);
    session.start(":").unwrap();
    session.transport.reads.extend([
        Some(b"output".to_vec()),
        None,
        None,
        Some([b"stopped", prefix.as_slice(), b"148:3\x1f"].concat()),
        Some([prefix.as_slice(), b"0:4\x1f"].concat()),
    ]);
    let result = session.interrupt(2, TIMEOUT).unwrap();
    assert_eq!(result.output, b"outputstopped");
    assert_eq!(result.exit_code, 148);
    let writes = &session.transport.writes;
    assert_eq!(writes[2], b"\x03");
    assert_eq!(writes[3], b"\x03");
    assert_eq!(writes[4], b"\x1a");
    assert!(String::from_utf8_lossy(&writes[5]).contains("kill -9 %1"));
}

#[test]
fn ignores_idle_prompts_between_a_finished_command_and_the_next_output() {
    let config = BashConfig::new("bash");
    let (prefix, _) = prompts(&config);
    let mut session = enroll(config);
    session.start(":").unwrap();
    session.transport.reads.push_back(Some(
        [
            prefix.as_slice(),
            b"130:2\x1factual",
            prefix.as_slice(),
            b"0:3\x1f",
        ]
        .concat(),
    ));
    assert_eq!(
        session.wait(TIMEOUT).unwrap(),
        BashOutput {
            output: b"actual".to_vec(),
            exit_code: 0,
        }
    );
}

#[test]
fn rejects_nul_without_spawning_a_validator() {
    assert!(matches!(
        check_syntax("no-such-bash-command", "echo\0"),
        Err(BashSessionError::Syntax(BashSyntaxError {
            exit_code: None,
            ..
        }))
    ));
}
