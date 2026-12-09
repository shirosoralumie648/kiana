use std::io;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use super::{ProxyError, Target, blocked_protocol, canonical_domain, read_array};

pub(super) async fn read_target<S: AsyncRead + AsyncWrite + Unpin>(
    client: &mut S,
) -> Result<Target, ProxyError> {
    let [_, count] = read_array(client).await?;
    let mut methods = vec![0; usize::from(count)];
    client.read_exact(&mut methods).await?;
    if !methods.contains(&0) {
        client.write_all(&[5, 255]).await?;
        return Err(blocked_protocol());
    }
    client.write_all(&[5, 0]).await?;
    let [version, command, reserved, address_kind] = read_array(client).await?;
    if (version, reserved, command, address_kind) != (5, 0, 1, 3) {
        reply(client, if command != 1 { 7 } else { 8 }).await?;
        return Err(blocked_protocol());
    }
    let length = usize::from(client.read_u8().await?);
    let mut domain = vec![0; length];
    client.read_exact(&mut domain).await?;
    let port = client.read_u16().await?;
    let domain = match std::str::from_utf8(&domain)
        .ok()
        .and_then(|host| canonical_domain(host).ok())
    {
        Some(domain) => domain,
        None => {
            reply(client, 8).await?;
            return Err(blocked_protocol());
        }
    };
    Ok(Target { domain, port })
}

pub(super) async fn reply(client: &mut (impl AsyncWrite + Unpin), status: u8) -> io::Result<()> {
    client.write_all(&[5, status, 0, 1, 0, 0, 0, 0, 0, 0]).await
}
