//! Signal handling, structured exits, and independent emergency terminal recovery.

use std::io::{self, IsTerminal, Write};
use std::rc::Rc;
use std::sync::Once;
use std::sync::atomic::{AtomicPtr, Ordering};

use futures::task::AtomicWaker;
use kiana_core::config::APP_NAME;
use tokio_util::sync::CancellationToken;

use super::InteractiveMode;

mod terminal_recovery;
#[cfg(unix)]
mod unix_signals;

pub(crate) use terminal_recovery::TerminalRecovery;
pub(crate) use terminal_recovery::restore as restore_terminal_after_panic;

/// The source of a completed interactive-mode exit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitReason {
    Requested,
    Signal,
    TerminalDisconnected,
    FatalRuntimeError,
    UncaughtError,
    Panic,
}

/// Exit information for the host after the interactive loop has returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InteractiveExit {
    pub code: i32,
    pub resume_hint: Option<String>,
    pub reason: ExitReason,
}

pub(crate) fn is_dead_terminal_error(error: &io::Error) -> bool {
    #[cfg(unix)]
    if matches!(
        error.raw_os_error(),
        Some(libc::EIO | libc::EPIPE | libc::ENOTCONN | libc::ENOTTY)
    ) {
        return true;
    }
    #[cfg(windows)]
    {
        const ERROR_BROKEN_PIPE: i32 = 109;
        const ERROR_NO_DATA: i32 = 232;
        if matches!(
            error.raw_os_error(),
            Some(ERROR_BROKEN_PIPE | ERROR_NO_DATA)
        ) {
            return true;
        }
    }
    matches!(
        error.kind(),
        io::ErrorKind::BrokenPipe | io::ErrorKind::NotConnected
    )
}

type ExitHook = Box<dyn FnMut(i32)>;
type StdoutHook = Box<dyn FnMut(&str)>;

thread_local! {
    static EXIT_HOOK: std::cell::RefCell<Option<ExitHook>> = const { std::cell::RefCell::new(None) };
    static STDOUT_HOOK: std::cell::RefCell<Option<StdoutHook>> = const { std::cell::RefCell::new(None) };
    static STDOUT_IS_TTY_OVERRIDE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    static PANIC_OWNER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[doc(hidden)]
pub fn set_exit_hook_for_test(hook: Option<ExitHook>) {
    EXIT_HOOK.with(|slot| *slot.borrow_mut() = hook);
}

#[doc(hidden)]
pub fn set_stdout_hook_for_test(hook: Option<StdoutHook>) {
    STDOUT_HOOK.with(|slot| *slot.borrow_mut() = hook);
}

#[doc(hidden)]
pub fn set_stdout_is_tty_for_test(value: Option<bool>) {
    STDOUT_IS_TTY_OVERRIDE.with(|slot| slot.set(value));
}

fn write_stdout(text: &str) {
    let handled = STDOUT_HOOK.with(|slot| {
        if let Some(hook) = slot.borrow_mut().as_mut() {
            hook(text);
            return true;
        }
        false
    });
    if !handled {
        let _ = io::stdout().write_all(text.as_bytes());
    }
}

fn stdout_is_tty() -> bool {
    STDOUT_IS_TTY_OVERRIDE
        .with(std::cell::Cell::get)
        .unwrap_or_else(|| io::stdout().is_terminal())
}

fn stdout_supports_color() -> bool {
    std::env::var_os("NO_COLOR").is_none()
        && std::env::var("FORCE_COLOR").ok().as_deref() != Some("0")
        && stdout_is_tty()
}

#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub(crate) struct NodeFsError {
    message: String,
    #[source]
    source: io::Error,
}

impl NodeFsError {
    pub(crate) fn new(message: String, source: io::Error) -> Self {
        Self { message, source }
    }
}

static PANIC_WAKER: AtomicWaker = AtomicWaker::new();
static PENDING_PANIC: AtomicPtr<PanicDiagnostic> = AtomicPtr::new(std::ptr::null_mut());

struct PanicDiagnostic {
    message: String,
    location: String,
}

fn take_panic_diagnostic() -> Option<Box<PanicDiagnostic>> {
    let diagnostic = PENDING_PANIC.swap(std::ptr::null_mut(), Ordering::AcqRel);
    // SAFETY: only the swap winner owns the non-null pointer published by the hook.
    (!diagnostic.is_null()).then(|| unsafe { Box::from_raw(diagnostic) })
}

fn publish_panic(info: &std::panic::PanicHookInfo<'_>) {
    let message = if let Some(message) = info.payload().downcast_ref::<String>() {
        message.clone()
    } else if let Some(message) = info.payload().downcast_ref::<&str>() {
        (*message).to_string()
    } else if let Some(error) = info.payload().downcast_ref::<io::Error>() {
        error.to_string()
    } else {
        "Box<dyn Any>".to_string()
    };
    let diagnostic = Box::into_raw(Box::new(PanicDiagnostic {
        message,
        location: info
            .location()
            .map_or_else(String::new, ToString::to_string),
    }));
    if PENDING_PANIC
        .compare_exchange(
            std::ptr::null_mut(),
            diagnostic,
            Ordering::AcqRel,
            Ordering::Acquire,
        )
        .is_ok()
    {
        PANIC_WAKER.wake();
    } else {
        // SAFETY: the unsuccessful publication left ownership with this call.
        drop(unsafe { Box::from_raw(diagnostic) });
    }
}

fn install_uncaught_panic_hook() -> Cleanup {
    static INSTALLED: Once = Once::new();
    INSTALLED.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if PANIC_OWNER.try_with(std::cell::Cell::get).unwrap_or(false)
                && !crate::components::markdown_transform::panics_are_guarded()
            {
                terminal_recovery::restore();
                publish_panic(info);
            }
            previous(info);
        }));
    });
    let _ = take_panic_diagnostic();
    PANIC_OWNER.with(|owner| owner.set(true));
    Cleanup::new(|| {
        let _ = PANIC_OWNER.try_with(|owner| owner.set(false));
        let _ = take_panic_diagnostic();
    })
}

pub(crate) async fn wait_for_interactive_panic() {
    std::future::poll_fn(|cx| {
        PANIC_WAKER.register(cx.waker());
        if PENDING_PANIC.load(Ordering::Acquire).is_null() {
            std::task::Poll::Pending
        } else {
            std::task::Poll::Ready(())
        }
    })
    .await;
}

pub(crate) struct Cleanup(Option<Box<dyn FnOnce()>>);

impl Cleanup {
    pub(crate) fn new(action: impl FnOnce() + 'static) -> Self {
        Self(Some(Box::new(action)))
    }
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        if let Some(action) = self.0.take() {
            action();
        }
    }
}

impl InteractiveMode {
    pub fn last_exit(&self) -> Option<InteractiveExit> {
        self.inner.borrow().last_exit.clone()
    }

    pub fn exit_code(&self) -> i32 {
        self.inner
            .borrow()
            .last_exit
            .as_ref()
            .map_or(0, |exit| exit.code)
    }

    pub(crate) fn exit_notify(&self) -> CancellationToken {
        self.inner.borrow().exit_notify.clone()
    }

    pub(crate) fn begin_shutdown(&self) -> bool {
        let mut inner = self.inner.borrow_mut();
        !std::mem::replace(&mut inner.is_shutting_down, true)
    }

    pub(crate) fn complete_exit(&self, exit: InteractiveExit) {
        let code = exit.code;
        {
            let mut inner = self.inner.borrow_mut();
            if inner.last_exit.is_some() {
                return;
            }
            inner.last_exit = Some(exit);
            inner.exit_notify.cancel();
        }
        EXIT_HOOK.with(|slot| {
            if let Some(hook) = slot.borrow_mut().as_mut() {
                hook(code);
            }
        });
    }

    pub(crate) fn register_signal_handlers(&mut self) {
        self.unregister_signal_handlers();
        let mut handlers = vec![install_uncaught_panic_hook()];
        #[cfg(unix)]
        for signal in [libc::SIGTERM, libc::SIGHUP] {
            let Ok((reader, registration)) = unix_signals::register(signal) else {
                continue;
            };
            let weak = self.downgrade();
            let task = tokio::task::spawn_local(async move {
                if unix_signals::received(&reader).await.is_ok()
                    && let Some(inner) = weak.upgrade()
                {
                    InteractiveMode { inner }.shutdown(true).await;
                }
            });
            handlers.push(Cleanup::new(move || {
                drop(registration);
                task.abort();
            }));
        }
        #[cfg(not(unix))]
        {
            let weak = self.downgrade();
            let task = tokio::task::spawn_local(async move {
                if tokio::signal::ctrl_c().await.is_ok()
                    && let Some(inner) = weak.upgrade()
                {
                    InteractiveMode { inner }.shutdown(true).await;
                }
            });
            handlers.push(Cleanup::new(move || task.abort()));
        }
        self.inner.borrow_mut().signal_cleanup_handlers = handlers;
    }

    pub(crate) fn unregister_signal_handlers(&mut self) {
        let (handlers, suspend_cleanup) = {
            let mut inner = self.inner.borrow_mut();
            (
                std::mem::take(&mut inner.signal_cleanup_handlers),
                inner.suspend_cleanup.take(),
            )
        };
        drop(suspend_cleanup);
        drop(handlers);
    }

    pub(crate) async fn check_shutdown_requested(&mut self) {
        if self.inner.borrow().shutdown_requested {
            self.shutdown(false).await;
        }
    }

    pub(crate) async fn shutdown(&mut self, from_signal: bool) {
        if !self.begin_shutdown() {
            return;
        }
        let runtime = Rc::clone(&self.inner.borrow().runtime_host);
        if from_signal {
            kiana_core::shell::kill_tracked_detached_children();
            runtime.dispose().await;
        }
        self.disable_theme_auto_sync();
        drain_terminal_input(self).await;
        self.stop();
        if !from_signal {
            runtime.dispose().await;
        }
        let resume_hint = if from_signal {
            None
        } else {
            super::format_resume_command_with(&self.session(), stdout_is_tty())
        };
        if let Some(command) = &resume_hint {
            let label = if stdout_supports_color() {
                "\x1b[2mTo resume this session:\x1b[22m"
            } else {
                "To resume this session:"
            };
            write_stdout(&format!("{label} {command}\n"));
        }
        self.unregister_signal_handlers();
        let reason = if from_signal {
            ExitReason::Signal
        } else {
            ExitReason::Requested
        };
        self.complete_exit(InteractiveExit {
            code: 0,
            resume_hint,
            reason,
        });
    }

    pub(crate) fn emergency_terminal_exit(&mut self) {
        let _ = self.begin_shutdown();
        terminal_recovery::restore_modes_only();
        self.stop_without_terminal_output();
        self.unregister_signal_handlers();
        kiana_core::shell::kill_tracked_detached_children();
        self.complete_exit(InteractiveExit {
            code: 129,
            resume_hint: None,
            reason: ExitReason::TerminalDisconnected,
        });
    }

    pub(crate) fn uncaught_crash(
        &mut self,
        error: &(dyn std::error::Error + 'static),
        stack: Option<&str>,
    ) {
        let dead_terminal = error
            .downcast_ref::<io::Error>()
            .is_some_and(is_dead_terminal_error)
            || error
                .downcast_ref::<NodeFsError>()
                .is_some_and(|error| is_dead_terminal_error(&error.source));
        if dead_terminal {
            self.emergency_terminal_exit();
            return;
        }
        let message = error.to_string();
        let captured_stack;
        let stack = if stack.is_none() && error.is::<NodeFsError>() {
            captured_stack = format!(
                "Error: {message}\n{}",
                std::backtrace::Backtrace::force_capture()
            );
            Some(captured_stack.as_str())
        } else {
            stack
        };
        self.finish_crash(&message, stack, ExitReason::UncaughtError);
    }

    pub(crate) fn finish_interactive_panic(&mut self) {
        if let Some(diagnostic) = take_panic_diagnostic() {
            let stack = format!(
                "Error: {}\n    at {}",
                diagnostic.message, diagnostic.location
            );
            self.finish_crash(&diagnostic.message, Some(&stack), ExitReason::Panic);
        } else {
            self.finish_crash("Interactive task panicked", None, ExitReason::Panic);
        }
    }

    fn finish_crash(&mut self, message: &str, stack: Option<&str>, reason: ExitReason) {
        if self.last_exit().is_some() {
            return;
        }
        let _ = self.begin_shutdown();
        let restored = crate::components::markdown_transform::catch_unwind_guarded(
            std::panic::AssertUnwindSafe(|| self.stop_after_crash()),
        );
        self.unregister_signal_handlers();
        kiana_core::shell::kill_tracked_detached_children();
        let mut stderr = io::stderr();
        if restored.is_err() {
            let _ = writeln!(
                stderr,
                "Kiana could not finish cleaning up the crashed interface"
            );
        }
        let _ = writeln!(stderr, "{APP_NAME} exiting due to uncaughtException:");
        let _ = writeln!(stderr, "{}", stack.unwrap_or(message));
        if let Some(hint) = self.get_crash_extension_hint(stack) {
            let _ = writeln!(stderr, "\n{hint}");
        }
        if self.record_crash(
            kiana_resources::crash_log::CrashKind::UncaughtException,
            message,
            stack,
        ) {
            let _ = writeln!(stderr, "\n{}", self.crash_report_instructions());
        }
        self.complete_exit(InteractiveExit {
            code: 1,
            resume_hint: None,
            reason,
        });
    }

    pub(crate) fn handle_ctrl_z(&mut self) {
        #[cfg(unix)]
        self.handle_ctrl_z_with_platform(&mut ProcessCtrlZPlatform);
        #[cfg(not(unix))]
        self.handle_ctrl_z_with_platform(&mut UnsupportedCtrlZPlatform);
    }

    fn handle_ctrl_z_with_platform(&mut self, platform: &mut dyn CtrlZPlatform) {
        if platform.is_windows() {
            self.show_status("Suspend to background is not supported on Windows");
            return;
        }
        if self.inner.borrow().suspend_cleanup.is_some() {
            return;
        }

        let mut clear_keep_alive = platform.start_keep_alive();
        let mut remove_sigint = platform.ignore_sigint();
        let temporary_handlers = Cleanup::new(move || {
            clear_keep_alive();
            remove_sigint();
        });
        let weak = self.downgrade();
        let listener = platform.on_sigcont(Box::new(move || {
            if let Some(inner) = weak.upgrade() {
                InteractiveMode { inner }.resume_from_suspend();
            }
        }));
        let listener = match listener {
            Ok(listener) => listener,
            Err(error) => {
                self.show_error(&format!(
                    "Unable to register terminal continuation: {error}"
                ));
                return;
            }
        };
        self.inner.borrow_mut().suspend_cleanup = Some(Cleanup::new(move || {
            listener();
            drop(temporary_handlers);
        }));
        let preserve_screen = self.cockpit_transient_screen();
        self.inner
            .borrow_mut()
            .ui
            .stop(kiana_tui::tui::TuiStopOptions { preserve_screen });
        if let Err(error) = platform.kill_sigtstp() {
            self.resume_from_suspend();
            self.show_error(&format!("Unable to suspend the terminal: {error}"));
        }
    }

    fn resume_from_suspend(&mut self) {
        let cleanup = self.inner.borrow_mut().suspend_cleanup.take();
        if cleanup.is_none() {
            return;
        }
        drop(cleanup);
        if !self.inner.borrow().is_shutting_down {
            let session = self.session();
            let restore_progress = self.settings_manager().get_show_terminal_progress()
                && (session.is_streaming() || session.is_compacting());
            let mut inner = self.inner.borrow_mut();
            inner.ui.start();
            if restore_progress {
                inner.ui.terminal().borrow_mut().set_progress(true);
            }
            inner.ui.request_render(true);
        }
    }
}

#[doc(hidden)]
pub trait CtrlZPlatform {
    fn is_windows(&self) -> bool;
    fn start_keep_alive(&mut self) -> Box<dyn FnMut()>;
    fn ignore_sigint(&mut self) -> Box<dyn FnMut()>;
    fn on_sigcont(&mut self, handler: Box<dyn FnMut()>) -> io::Result<Box<dyn FnOnce()>>;
    fn kill_sigtstp(&mut self) -> io::Result<()>;
}

#[cfg(not(unix))]
struct UnsupportedCtrlZPlatform;

#[cfg(not(unix))]
impl CtrlZPlatform for UnsupportedCtrlZPlatform {
    fn is_windows(&self) -> bool {
        true
    }
    fn start_keep_alive(&mut self) -> Box<dyn FnMut()> {
        Box::new(|| {})
    }
    fn ignore_sigint(&mut self) -> Box<dyn FnMut()> {
        Box::new(|| {})
    }
    fn on_sigcont(&mut self, _handler: Box<dyn FnMut()>) -> io::Result<Box<dyn FnOnce()>> {
        Err(io::ErrorKind::Unsupported.into())
    }
    fn kill_sigtstp(&mut self) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[cfg(unix)]
struct ProcessCtrlZPlatform;

#[cfg(unix)]
impl CtrlZPlatform for ProcessCtrlZPlatform {
    fn is_windows(&self) -> bool {
        false
    }
    fn start_keep_alive(&mut self) -> Box<dyn FnMut()> {
        Box::new(|| {})
    }

    fn ignore_sigint(&mut self) -> Box<dyn FnMut()> {
        // SAFETY: libc accepts SIG_IGN here and returns the disposition for restoration.
        let previous = unsafe { libc::signal(libc::SIGINT, libc::SIG_IGN) };
        Box::new(move || {
            if previous != libc::SIG_ERR {
                // SAFETY: previous was obtained from the successful call above.
                unsafe { libc::signal(libc::SIGINT, previous) };
            }
        })
    }

    fn on_sigcont(&mut self, mut handler: Box<dyn FnMut()>) -> io::Result<Box<dyn FnOnce()>> {
        let (reader, registration) = unix_signals::register(libc::SIGCONT)?;
        let task = tokio::task::spawn_local(async move {
            if unix_signals::received(&reader).await.is_ok() {
                handler();
            }
        });
        Ok(Box::new(move || {
            drop(registration);
            task.abort();
        }))
    }

    fn kill_sigtstp(&mut self) -> io::Result<()> {
        // SAFETY: pid 0 targets the process's current process group.
        if unsafe { libc::kill(0, libc::SIGTSTP) } == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
}

async fn drain_terminal_input(mode: &InteractiveMode) {
    let terminal = mode.inner.borrow().ui.terminal();
    let future = terminal.borrow_mut().drain_input(1000, 50);
    future.await;
}

#[doc(hidden)]
impl InteractiveMode {
    pub async fn test_shutdown(&mut self, from_signal: bool) {
        self.shutdown(from_signal).await;
    }

    pub fn test_handle_ctrl_z_with_platform(&mut self, platform: &mut dyn CtrlZPlatform) {
        self.handle_ctrl_z_with_platform(platform);
    }

    pub fn test_uncaught_crash_code(&mut self, error: &(dyn std::error::Error + 'static)) -> i32 {
        self.uncaught_crash(error, None);
        self.exit_code()
    }

    pub fn test_emergency_terminal_exit_code(&mut self) -> i32 {
        self.emergency_terminal_exit();
        self.exit_code()
    }

    pub fn test_signal_cleanup_handler_count(&self) -> usize {
        self.inner.borrow().signal_cleanup_handlers.len()
    }

    pub fn test_unregister_signal_handlers(&mut self) {
        self.unregister_signal_handlers();
    }
}
