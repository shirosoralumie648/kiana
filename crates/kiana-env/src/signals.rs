//! Synchronously receive termination signals outside an async signal handler.

use std::io;
use std::mem::MaybeUninit;
use std::thread;

pub(super) struct TerminationSignals(libc::sigset_t);

impl TerminationSignals {
    /// Run on the daemon's initial thread so every subsequent thread inherits the mask.
    pub(super) fn block() -> io::Result<Self> {
        const SIGNALS: [libc::c_int; 3] = [libc::SIGTERM, libc::SIGHUP, libc::SIGINT];
        let mut set = MaybeUninit::uninit();
        // SAFETY: sigemptyset initializes the set before it is passed to other libc functions.
        unsafe {
            if libc::sigemptyset(set.as_mut_ptr()) != 0 {
                return Err(io::Error::last_os_error());
            }
            let mut set = set.assume_init();
            for signal in SIGNALS {
                if libc::sigaddset(&mut set, signal) != 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            let result = libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
            if result != 0 {
                return Err(io::Error::from_raw_os_error(result));
            }
            // The launching shell can inherit ignored signals. SIGCHLD must remain waitable.
            for signal in [libc::SIGCHLD].into_iter().chain(SIGNALS) {
                if libc::signal(signal, libc::SIG_DFL) == libc::SIG_ERR {
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(Self(set))
        }
    }

    pub(super) fn listen(
        self,
        shutdown: impl FnOnce(io::Result<&'static str>) + Send + 'static,
    ) -> io::Result<()> {
        // Capture the complete wrapper, including on Unix platforms with a non-scalar sigset_t.
        thread::Builder::new()
            .name("kiana-env-signals".into())
            .spawn(move || shutdown(self.wait()))?;
        Ok(())
    }

    fn wait(self) -> io::Result<&'static str> {
        let mut signal = 0;
        // SAFETY: the set contains only blocked termination signals and signal is writable.
        let result = unsafe { libc::sigwait(&self.0, &mut signal) };
        if result != 0 {
            return Err(io::Error::from_raw_os_error(result));
        }
        match signal {
            libc::SIGTERM => Ok("SIGTERM"),
            libc::SIGHUP => Ok("SIGHUP"),
            libc::SIGINT => Ok("SIGINT"),
            _ => Err(io::Error::other(format!("unexpected signal {signal}"))),
        }
    }
}
