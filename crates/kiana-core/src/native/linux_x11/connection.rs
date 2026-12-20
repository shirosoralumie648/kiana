//! X11 connections with one shared deadline for the handshake and replies.
use std::time::{Duration, Instant};

use super::DeadlineStream;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, KeyButMask};
use x11rb::reexports::x11rb_protocol::parse_display::{ConnectAddress, parse_display};
use x11rb::reexports::x11rb_protocol::xauth::get_auth;
use x11rb::rust_connection::{DefaultStream, RustConnection};

pub(super) fn connect(
    timeout: Duration,
    local_only: bool,
) -> Option<(RustConnection<DeadlineStream>, usize)> {
    let deadline = Instant::now() + timeout;
    let parsed = parse_display(None).ok()?;
    let screen = usize::from(parsed.screen);
    for address in parsed.connect_instruction() {
        if local_only && !matches!(address, ConnectAddress::Socket(_)) {
            continue;
        }
        let Ok((stream, (family, peer))) = DefaultStream::connect(&address) else {
            continue;
        };
        let (auth_name, auth_data) = get_auth(family, &peer, parsed.display)
            .ok()
            .flatten()
            .unwrap_or_default();
        let stream = DeadlineStream {
            inner: stream,
            deadline,
        };
        if let Ok(connection) =
            RustConnection::connect_to_stream_with_auth_info(stream, screen, auth_name, auth_data)
        {
            return Some((connection, screen));
        }
    }
    None
}

/// Called only for an ambiguous, isolated HT byte in a local GNOME Terminal.
/// No key or pointer event subscription. Use only the modifier mask and
/// require that a GNOME Terminal window has focus. Any error leaves Tab alone.
pub(crate) fn gnome_control_held() -> Option<bool> {
    let (conn, _) = connect(Duration::from_millis(25), true)?;
    let focus = conn.get_input_focus().ok()?.reply().ok()?.focus;
    if focus <= 1 {
        return None;
    }
    let mask = conn.query_pointer(focus).ok()?.reply().ok()?.mask;
    if !mask.contains(KeyButMask::CONTROL) {
        return Some(false);
    }
    let class = conn
        .get_property(false, focus, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 64)
        .ok()?
        .reply()
        .ok()?;
    Some(class.value.split(|b| *b == 0).any(|s| {
        s.eq_ignore_ascii_case(b"gnome-terminal")
            || s.eq_ignore_ascii_case(b"gnome-terminal-server")
    }))
}
