//! Minimal RFC 6455 server fixture for the CLI, which has no WebSocket server dependency.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use kiana_server::mesh_client::{
    MeshTaskStatus, MeshWireFrame, decode_mesh_frame, encode_mesh_frame,
};
use serde_json::Value;

const TIMEOUT: Duration = Duration::from_secs(10);

pub(super) struct Cli(Option<Child>);

impl Cli {
    pub(super) fn spawn(command: &mut Command) -> Self {
        let child = command
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start kiana connect");
        Self(Some(child))
    }

    #[cfg(unix)]
    pub(super) fn interrupt(&self) {
        let pid = self.0.as_ref().unwrap().id().try_into().unwrap();
        // SAFETY: This is the PID of this test's still-open child process.
        assert_eq!(unsafe { libc::kill(pid, libc::SIGINT) }, 0);
    }

    pub(super) fn output(&mut self) -> Output {
        self.0.take().unwrap().wait_with_output().unwrap()
    }
}

impl Drop for Cli {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

pub(super) struct Relay(TcpStream);

impl Relay {
    pub(super) fn accept(listener: &TcpListener, cli: &mut Cli, token: &str) -> Self {
        listener.set_nonblocking(true).unwrap();
        let expiration = Instant::now() + TIMEOUT;
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    if cli.0.as_mut().unwrap().try_wait().unwrap().is_some() {
                        panic!(
                            "CLI exited before opening a relay connection: {:?}",
                            cli.output()
                        );
                    }
                    assert!(
                        Instant::now() < expiration,
                        "CLI did not open a relay connection"
                    );
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("could not accept relay connection: {error}"),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream.set_read_timeout(Some(TIMEOUT)).unwrap();
        stream.set_write_timeout(Some(TIMEOUT)).unwrap();
        let request = read_request(&mut stream);
        assert!(request.starts_with("GET /mesh HTTP/1.1\r\n"));
        assert_eq!(header(&request, "Upgrade"), Some("websocket"));
        assert_eq!(
            header(&request, "Authorization"),
            Some(format!("Bearer {token}").as_str()),
        );
        let key = header(&request, "Sec-WebSocket-Key").expect("WebSocket key");
        let accept = accept_key(key);
        write!(
            stream,
            "HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Accept: {accept}\r\n\r\n",
        )
        .unwrap();
        Self(stream)
    }

    pub(super) fn send(&mut self, frame: &MeshWireFrame) {
        self.send_frame(1, encode_mesh_frame(frame).unwrap().as_bytes());
    }

    pub(super) fn result(&mut self, id: &str) -> (MeshTaskStatus, Option<Value>, Option<String>) {
        let mut chunk = None;
        loop {
            let (opcode, bytes) = self.read_frame();
            assert_eq!(opcode, 1);
            match decode_mesh_frame(std::str::from_utf8(&bytes).unwrap()).unwrap() {
                MeshWireFrame::Heartbeat => self.send(&MeshWireFrame::HeartbeatAck { at: 0 }),
                MeshWireFrame::StreamChunk { task_id, content } => {
                    assert_eq!(task_id, id);
                    assert!(chunk.is_none());
                    chunk = Some(serde_json::from_str::<Value>(&content).unwrap());
                }
                MeshWireFrame::TaskResult {
                    task_id,
                    status,
                    output,
                    error_message,
                } => {
                    assert_eq!(task_id, id);
                    assert_eq!(chunk, output);
                    return (status, output, error_message);
                }
                frame => panic!("unexpected relay frame: {frame:?}"),
            }
        }
    }

    #[cfg(unix)]
    pub(super) fn finish_close(&mut self) {
        let (opcode, payload) = self.read_frame();
        assert_eq!(opcode, 8);
        assert_eq!(payload, 1000u16.to_be_bytes());
        self.send_close();
    }

    pub(super) fn send_close(&mut self) {
        self.send_frame(8, &1000u16.to_be_bytes());
    }

    fn send_frame(&mut self, opcode: u8, payload: &[u8]) {
        let mut frame = vec![0x80 | opcode];
        if payload.len() < 126 {
            frame.push(u8::try_from(payload.len()).unwrap());
        } else {
            frame.push(126);
            frame.extend_from_slice(&u16::try_from(payload.len()).unwrap().to_be_bytes());
        }
        frame.extend_from_slice(payload);
        self.0.write_all(&frame).unwrap();
    }

    fn read_frame(&mut self) -> (u8, Vec<u8>) {
        let [flags, length] = self.read_array();
        assert_eq!(
            flags & 0xf0,
            0x80,
            "non-fragmented frame with no extensions"
        );
        assert_ne!(length & 0x80, 0, "client frames must be masked");
        let length = match length & 0x7f {
            126 => usize::from(u16::from_be_bytes(self.read_array())),
            127 => panic!("test fixture requires a bounded frame size"),
            length => usize::from(length),
        };
        let mask: [u8; 4] = self.read_array();
        let mut payload = vec![0; length];
        self.0.read_exact(&mut payload).unwrap();
        for (byte, mask) in payload.iter_mut().zip(mask.iter().cycle()) {
            *byte ^= mask;
        }
        (flags & 0x0f, payload)
    }

    fn read_array<const N: usize>(&mut self) -> [u8; N] {
        let mut bytes = [0; N];
        self.0.read_exact(&mut bytes).unwrap();
        bytes
    }
}

fn read_request(stream: &mut TcpStream) -> String {
    let mut request = Vec::new();
    while !request.ends_with(b"\r\n\r\n") {
        assert!(request.len() < 8192, "bounded upgrade request");
        let mut byte = [0];
        stream.read_exact(&mut byte).unwrap();
        request.push(byte[0]);
    }
    String::from_utf8(request).unwrap()
}

fn header<'a>(request: &'a str, name: &str) -> Option<&'a str> {
    request.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.eq_ignore_ascii_case(name).then(|| value.trim())
    })
}

fn accept_key(key: &str) -> String {
    // RFC 6455 always supplies a 24-byte base64 key. The key and GUID fill 60 bytes,
    // so SHA-1 padding occupies the tail of this fixed two-block message.
    const GUID: &[u8] = b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
    assert_eq!(key.len(), 24);
    let mut input = [0; 128];
    input[..24].copy_from_slice(key.as_bytes());
    input[24..60].copy_from_slice(GUID);
    input[60] = 0x80;
    input[120..].copy_from_slice(&480u64.to_be_bytes());
    let mut digest = [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476, 0xc3d2e1f0];
    for block in input.as_chunks::<64>().0 {
        sha1_block(block, &mut digest);
    }
    let bytes: Vec<_> = digest.into_iter().flat_map(u32::to_be_bytes).collect();
    base64(&bytes)
}

fn sha1_block(block: &[u8; 64], digest: &mut [u32; 5]) {
    let mut words = [0u32; 80];
    for (word, input) in words.iter_mut().zip(block.as_chunks::<4>().0) {
        *word = u32::from_be_bytes(*input);
    }
    for index in 16..80 {
        words[index] =
            (words[index - 3] ^ words[index - 8] ^ words[index - 14] ^ words[index - 16])
                .rotate_left(1);
    }
    let [mut a, mut b, mut c, mut d, mut e] = *digest;
    for (index, word) in words.into_iter().enumerate() {
        let (function, constant) = match index {
            0..20 => ((b & c) | (!b & d), 0x5a827999),
            20..40 => (b ^ c ^ d, 0x6ed9eba1),
            40..60 => ((b & c) | (b & d) | (c & d), 0x8f1bbcdc),
            _ => (b ^ c ^ d, 0xca62c1d6),
        };
        let next = a
            .rotate_left(5)
            .wrapping_add(function)
            .wrapping_add(e)
            .wrapping_add(constant)
            .wrapping_add(word);
        [a, b, c, d, e] = [next, a, b.rotate_left(30), c, d];
    }
    for (value, word) in digest.iter_mut().zip([a, b, c, d, e]) {
        *value = value.wrapping_add(word);
    }
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::new();
    for chunk in bytes.chunks(3) {
        let [first, second, third] = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        text.push(char::from(ALPHABET[usize::from(first >> 2)]));
        text.push(char::from(
            ALPHABET[usize::from((first & 3) << 4 | second >> 4)],
        ));
        text.push(if chunk.len() > 1 {
            char::from(ALPHABET[usize::from((second & 15) << 2 | third >> 6)])
        } else {
            '='
        });
        text.push(if chunk.len() > 2 {
            char::from(ALPHABET[usize::from(third & 63)])
        } else {
            '='
        });
    }
    text
}

#[test]
fn websocket_upgrade_accept_matches_rfc6455() {
    assert_eq!(
        accept_key("dGhlIHNhbXBsZSBub25jZQ=="),
        "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=",
    );
}
