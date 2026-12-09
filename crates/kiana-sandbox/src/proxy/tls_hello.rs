//! Bounded inspection of the first cleartext TLS handshake. Forward exactly
//! the records read here after checking SNI. No TLS termination occurs.

use std::io;

use tokio::io::{AsyncRead, AsyncReadExt};

use super::{canonical_domain, read_array};

const MAX_RECORD: usize = 16 * 1024;
const MAX_CLIENT_HELLO: usize = 64 * 1024;
const MAX_CLIENT_HELLO_RECORDS: usize = 16;

pub(super) async fn read_matching(
    read: &mut (impl AsyncRead + Unpin),
    domain: &str,
) -> io::Result<Vec<u8>> {
    let mut wire = Vec::new();
    let mut message = Vec::new();
    for _ in 0..MAX_CLIENT_HELLO_RECORDS {
        let header: [u8; 5] = read_array(read).await?;
        let length = usize::from(u16::from_be_bytes([header[3], header[4]]));
        if header[0] != 22
            || header[1] != 3
            || !matches!(header[2], 1..=3)
            || length == 0
            || length > MAX_RECORD
            || message.len() + length > MAX_CLIENT_HELLO
        {
            return Err(invalid());
        }
        let start = message.len();
        message.resize(start + length, 0);
        read.read_exact(&mut message[start..]).await?;
        wire.extend_from_slice(&header);
        wire.extend_from_slice(&message[start..]);
        match message.as_slice() {
            [1, a, b, c, rest @ ..] => {
                let body_length = u32::from_be_bytes([0, *a, *b, *c]) as usize;
                if body_length > MAX_CLIENT_HELLO - 4 || rest.len() > body_length {
                    return Err(invalid());
                }
                if rest.len() == body_length {
                    let sni = parse_client_hello(rest).ok_or_else(invalid)?;
                    return if sni == domain {
                        Ok(wire)
                    } else {
                        Err(invalid())
                    };
                }
            }
            [1, ..] => {}
            _ => return Err(invalid()),
        }
    }
    Err(invalid())
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "missing or mismatched plaintext TLS server name",
    )
}

fn parse_client_hello(mut hello: &[u8]) -> Option<String> {
    if take(&mut hello, 2)? != [3, 3] {
        return None;
    }
    take(&mut hello, 32)?; // Client random.
    let session_id_length = take_u8(&mut hello)?;
    if session_id_length > 32 {
        return None;
    }
    take(&mut hello, session_id_length)?;
    let cipher_length = take_u16(&mut hello)?;
    if cipher_length < 2 || !cipher_length.is_multiple_of(2) {
        return None;
    }
    take(&mut hello, cipher_length)?;
    let compression_length = take_u8(&mut hello)?;
    if compression_length == 0 || !take(&mut hello, compression_length)?.contains(&0) {
        return None;
    }

    let extension_length = take_u16(&mut hello)?;
    if hello.len() != extension_length {
        return None;
    }
    let mut sni = None;
    while !hello.is_empty() {
        let kind = take_u16(&mut hello)?;
        let length = take_u16(&mut hello)?;
        let extension = take(&mut hello, length)?;
        match kind {
            0 if sni.is_none() => sni = Some(server_name(extension)?),
            0 | 0xfe0d | 0xffce => return None, // Duplicate SNI, ECH, or legacy ESNI.
            _ => {}
        }
    }
    sni
}

fn server_name(mut extension: &[u8]) -> Option<String> {
    let list_length = take_u16(&mut extension)?;
    if extension.len() != list_length || take_u8(&mut extension)? != 0 {
        return None;
    }
    let name_length = take_u16(&mut extension)?;
    if extension.len() != name_length || !extension.is_ascii() {
        return None;
    }
    canonical_domain(std::str::from_utf8(extension).ok()?).ok()
}

fn take<'a>(data: &mut &'a [u8], length: usize) -> Option<&'a [u8]> {
    let (read, rest) = data.split_at_checked(length)?;
    *data = rest;
    Some(read)
}

fn take_u8(data: &mut &[u8]) -> Option<usize> {
    Some(usize::from(take(data, 1)?[0]))
}

fn take_u16(data: &mut &[u8]) -> Option<usize> {
    let bytes = take(data, 2)?.try_into().ok()?;
    Some(usize::from(u16::from_be_bytes(bytes)))
}

#[cfg(test)]
pub(super) fn test_hello(sni: &str, extra_extensions: &[u8]) -> Vec<u8> {
    let name = sni.as_bytes();
    let mut extensions = vec![0, 0];
    extensions.extend(((name.len() + 5) as u16).to_be_bytes());
    extensions.extend(((name.len() + 3) as u16).to_be_bytes());
    extensions.push(0);
    extensions.extend((name.len() as u16).to_be_bytes());
    extensions.extend(name);
    extensions.extend(extra_extensions);

    let mut body = vec![3, 3];
    body.extend([0; 32]);
    body.extend([0, 0, 2, 0x13, 0x01, 1, 0]);
    body.extend((extensions.len() as u16).to_be_bytes());
    body.extend(extensions);
    let mut message = vec![1, 0];
    message.extend((body.len() as u16).to_be_bytes());
    message.extend(body);
    record(&message)
}

#[cfg(test)]
fn record(message: &[u8]) -> Vec<u8> {
    let mut wire = vec![22, 3, 1];
    wire.extend((message.len() as u16).to_be_bytes());
    wire.extend(message);
    wire
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn client_hello_passes_exact_records_split_at_arbitrary_boundaries() {
        let hello = test_hello("index.crates.io", &[]);
        let fragmented = [record(&hello[5..7]), record(&hello[7..])].concat();
        assert_eq!(
            read_matching(&mut fragmented.as_slice(), "index.crates.io")
                .await
                .unwrap(),
            fragmented
        );
    }

    #[tokio::test]
    async fn foreign_sni_opaque_client_hello_and_ech_are_rejected() {
        let mismatch = test_hello("pypi.org", &[]);
        let ech = test_hello("index.crates.io", &[0xfe, 0x0d, 0, 0]);
        let duplicate_sni = test_hello("index.crates.io", &[0, 0, 0, 0]);
        for input in [&mismatch[..], &ech[..], &duplicate_sni[..], b"not tls"] {
            assert!(
                read_matching(&mut &*input, "index.crates.io")
                    .await
                    .is_err()
            );
        }
    }
}
