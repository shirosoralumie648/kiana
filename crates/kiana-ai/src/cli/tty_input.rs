//! A cancellable, hidden terminal answer shared by both command-line clients.
//! No background thread remains blocked on stdin after the browser wins.
//! Pipes are intentionally handled separately by --api-key-stdin.
use super::{AuthError, IsTerminal, terminal_echo};
use std::time::Duration;

const MAX_INPUT: usize = 16 * 1024;

fn failed() -> AuthError {
    AuthError::new("Could not read protected terminal input")
}

/// Turn off echo before printing the prompt and discard incomplete input on
/// drop, including when an OAuth callback resolves or the user cancels.
pub async fn read_terminal_answer(show: impl FnOnce()) -> Result<Option<String>, AuthError> {
    if !std::io::stdin().is_terminal() {
        return Err(failed());
    }
    let _guard = terminal_echo::EchoGuard::hide().map_err(|_| failed())?;
    show();
    read().await
}

#[cfg(unix)]
async fn read() -> Result<Option<String>, AuthError> {
    use std::io::Read;
    // The terminal stays in canonical mode. There is one consumer of stdin,
    // so poll reports an entire line or EOF before we touch the descriptor.
    while !super::poll_stdin() {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let mut bytes = vec![0u8; MAX_INPUT + 1];
    let n = std::io::stdin()
        .lock()
        .read(&mut bytes)
        .map_err(|_| failed())?;
    if n == 0 {
        return Ok(None);
    }
    if n > MAX_INPUT || bytes[n - 1] != b'\n' {
        return Err(failed());
    }
    bytes.truncate(n - 1);
    if bytes.last() == Some(&b'\r') {
        bytes.pop();
    }
    String::from_utf8(bytes).map(Some).map_err(|_| failed())
}

#[cfg(windows)]
fn console_input(buffer: &mut Vec<u16>) -> Result<Option<String>, AuthError> {
    use windows_sys::Win32::System::Console::{
        GetNumberOfConsoleInputEvents, GetStdHandle, INPUT_RECORD, KEY_EVENT, ReadConsoleInputW,
        STD_INPUT_HANDLE,
    };
    // SAFETY: EchoGuard checked the process-owned console handle. We are
    // its sole reader and consume at most the number of available records.
    let input = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
    let mut count = 0;
    // SAFETY: count points to writable space for one DWORD.
    if unsafe { GetNumberOfConsoleInputEvents(input, &mut count) } == 0 {
        return Err(failed());
    }
    if count == 0 {
        return Ok(None);
    }
    let mut events = [INPUT_RECORD::default(); 64];
    let limit = count.min(events.len() as u32);
    // SAFETY: limit is bounded by the output array and count is writable.
    if unsafe { ReadConsoleInputW(input, events.as_mut_ptr(), limit, &mut count) } == 0 {
        return Err(failed());
    }
    for event in events.iter().take(count as usize) {
        if u32::from(event.EventType) != KEY_EVENT {
            continue;
        }
        // SAFETY: the KEY_EVENT tag selects the KeyEvent and UnicodeChar fields for W.
        let key = unsafe { event.Event.KeyEvent };
        if key.bKeyDown == 0 {
            continue;
        }
        // SAFETY: ReadConsoleInputW produces UTF-16 code units.
        let unit = unsafe { key.uChar.UnicodeChar };
        for _ in 0..key.wRepeatCount {
            match unit {
                0 => {}
                8 => {
                    buffer.pop();
                }
                13 => return String::from_utf16(buffer).map(Some).map_err(|_| failed()),
                1..=31 => return Err(failed()),
                _ if buffer.len() < MAX_INPUT => buffer.push(unit),
                _ => return Err(failed()),
            }
        }
    }
    Ok(None)
}

#[cfg(windows)]
async fn read() -> Result<Option<String>, AuthError> {
    let mut buffer = Vec::new();
    loop {
        if let Some(line) = console_input(&mut buffer)? {
            return Ok(Some(line));
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

#[cfg(not(any(unix, windows)))]
async fn read() -> Result<Option<String>, AuthError> {
    Err(failed())
}
