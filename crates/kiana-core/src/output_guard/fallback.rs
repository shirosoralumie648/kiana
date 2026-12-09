use std::io::{self, Write};
use std::time::{Duration, Instant};

use super::{OUTPUT_TIMEOUT, set_stdout_write_hook, write_tui_stdout_bytes};

pub(super) struct Redirect;

impl Redirect {
    pub(super) fn take_over() -> io::Result<Self> {
        set_stdout_write_hook(Some(write_tui_stdout_bytes));
        Ok(Self)
    }

    pub(super) fn restore(&self) -> io::Result<()> {
        set_stdout_write_hook(None);
        Ok(())
    }
}

pub(super) fn flush_ordinary_stdout(stdout: &mut io::StdoutLock<'_>) -> io::Result<()> {
    stdout.flush()
}

pub(super) struct Destination;

impl Destination {
    pub(super) fn capture(_redirect: Option<&Redirect>) -> io::Result<Self> {
        Ok(Self)
    }

    pub(super) fn write(&self, mut bytes: &[u8]) -> io::Result<()> {
        let deadline = Instant::now() + OUTPUT_TIMEOUT;
        while !bytes.is_empty() {
            match io::stdout().write(bytes) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(written) => bytes = &bytes[written..],
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if Instant::now() >= deadline {
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                    // The stdout lock from this attempted write has been released.
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => return Err(error),
            }
        }
        io::stdout().flush()
    }
}

pub(super) fn prepare_writer() -> io::Result<()> {
    Ok(())
}
