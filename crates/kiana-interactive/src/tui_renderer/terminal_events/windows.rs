use std::ffi::c_void;
use std::io;
use std::os::windows::io::AsRawHandle;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::time::Duration;

use tokio::sync::Notify;

const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
const STD_INPUT_HANDLE: u32 = -10i32 as u32;
const ENABLE_VIRTUAL_TERMINAL_OUTPUT: u32 = 0x0005;

#[repr(C)]
#[derive(Default)]
struct ConsoleSize {
    size: [i16; 2],
    cursor: [i16; 2],
    attributes: u16,
    window: [i16; 4],
    maximum_size: [i16; 2],
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetStdHandle(which: u32) -> *mut c_void;
    fn GetConsoleMode(handle: *mut c_void, mode: *mut u32) -> i32;
    fn SetConsoleMode(handle: *mut c_void, mode: u32) -> i32;
    fn GetConsoleScreenBufferInfo(handle: *mut c_void, info: *mut ConsoleSize) -> i32;
    fn CancelSynchronousIo(thread: *mut c_void) -> i32;
    fn ReadConsoleW(
        input: *mut c_void,
        buffer: *mut u16,
        capacity: u32,
        read: *mut u32,
        control: *mut c_void,
    ) -> i32;
    fn ReadFile(
        input: *mut c_void,
        buffer: *mut u8,
        capacity: u32,
        read: *mut u32,
        overlapped: *mut c_void,
    ) -> i32;
}

pub(super) struct OutputMode {
    handle: *mut c_void,
    original: u32,
}

impl OutputMode {
    pub(super) fn enable() -> Option<Self> {
        let mut original = 0;
        // SAFETY: mode uses the standard output handle and a writable DWORD.
        unsafe {
            let handle = GetStdHandle(STD_OUTPUT_HANDLE);
            if GetConsoleMode(handle, &mut original) == 0 {
                return None;
            }
            let mode = original | ENABLE_VIRTUAL_TERMINAL_OUTPUT;
            if mode == original || SetConsoleMode(handle, mode) == 0 {
                return None;
            }
            Some(Self { handle, original })
        }
    }
}

impl Drop for OutputMode {
    fn drop(&mut self) {
        // SAFETY: this is the standard output handle used to save the original mode.
        unsafe { SetConsoleMode(self.handle, self.original) };
    }
}

pub(super) fn terminal_size() -> (Option<usize>, Option<usize>) {
    let mut size = ConsoleSize::default();
    // SAFETY: GetConsoleScreenBufferInfo stores the result in this initialized C-layout buffer.
    if unsafe { GetConsoleScreenBufferInfo(GetStdHandle(STD_OUTPUT_HANDLE), &mut size) } == 0 {
        return (None, None);
    }
    let [left, top, right, bottom] = size.window.map(i32::from);
    (
        usize::try_from(right - left + 1)
            .ok()
            .filter(|&size| size > 0),
        usize::try_from(bottom - top + 1)
            .ok()
            .filter(|&size| size > 0),
    )
}

pub(super) struct InputWorker {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
    resize_thread: Option<JoinHandle<()>>,
}

struct NativeInput {
    handle: *mut c_void,
    is_console: bool,
    pending_high_surrogate: Option<u16>,
}

impl NativeInput {
    fn open() -> Self {
        let mut mode = 0;
        // SAFETY: querying the standard handle and console mode only reads process state.
        let (handle, is_console) = unsafe {
            let handle = GetStdHandle(STD_INPUT_HANDLE);
            (handle, GetConsoleMode(handle, &mut mode) != 0)
        };
        Self {
            handle,
            is_console,
            pending_high_surrogate: None,
        }
    }

    fn read(&mut self) -> io::Result<Vec<u8>> {
        if self.is_console {
            return self.read_console();
        }
        let mut buffer = vec![0; 8192];
        let mut read = 0;
        // SAFETY: the handle belongs to process stdin. Buffer/read pointers remain valid for
        // the synchronous call. This bypasses Rust's buffered stdin lock during cancellation.
        if unsafe {
            ReadFile(
                self.handle,
                buffer.as_mut_ptr(),
                8192,
                &mut read,
                std::ptr::null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        buffer.truncate(read as usize);
        Ok(buffer)
    }

    fn read_console(&mut self) -> io::Result<Vec<u8>> {
        let mut wide = [0; 2048];
        let prefix = usize::from(self.pending_high_surrogate.is_some());
        wide[0] = self.pending_high_surrogate.take().unwrap_or_default();
        let mut read = 0;
        let buffer = &mut wide[prefix..];
        // SAFETY: `buffer` has room for the reported capacity in UTF-16 code units. The
        // process stdin handle identifies a console and this is a synchronous read.
        if unsafe {
            ReadConsoleW(
                self.handle,
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                &mut read,
                std::ptr::null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        if read == 0 {
            return Ok(Vec::new());
        }
        let mut length = prefix + read as usize;
        if (0xd800..=0xdbff).contains(&wide[length - 1]) {
            length -= 1;
            self.pending_high_surrogate = Some(wide[length]);
        }
        Ok(String::from_utf16_lossy(&wide[..length]).into_bytes())
    }
}

impl InputWorker {
    pub(super) fn start(
        wake: Arc<Notify>,
        resize: Arc<Notify>,
        size: (Option<usize>, Option<usize>),
    ) -> Option<(Self, mpsc::Receiver<Vec<u8>>)> {
        let stop = Arc::new(AtomicBool::new(false));
        let reader_stop = Arc::clone(&stop);
        let (sender, receiver) = mpsc::sync_channel(16);
        let thread = std::thread::Builder::new()
            .name("kiana-terminal-input".to_string())
            .spawn(move || {
                let mut stdin = NativeInput::open();
                while !reader_stop.load(Ordering::Acquire) {
                    match stdin.read() {
                        Ok(bytes) if !bytes.is_empty() => {
                            if sender.send(bytes).is_err() {
                                break;
                            }
                            wake.notify_one();
                        }
                        Ok(_) if stdin.pending_high_surrogate.is_some() => continue,
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                        _ => break,
                    }
                }
            })
            .ok()?;
        let resize_stop = Arc::clone(&stop);
        let resize_thread = std::thread::Builder::new()
            .name("kiana-terminal-size".to_string())
            .spawn(move || {
                let mut previous = size;
                while !resize_stop.load(Ordering::Acquire) {
                    let current = terminal_size();
                    if current != previous {
                        previous = current;
                        resize.notify_one();
                    }
                    // The high-level Win32 input API filters out window-size events. Keep
                    // that compatibility probe off the UI thread and only publish changes.
                    std::thread::park_timeout(Duration::from_millis(200));
                }
            })
            .ok();
        Some((
            Self {
                stop,
                thread,
                resize_thread,
            },
            receiver,
        ))
    }
}

impl Drop for InputWorker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.resize_thread.take() {
            thread.thread().unpark();
            let _ = thread.join();
        }
        while !self.thread.is_finished() {
            // SAFETY: the JoinHandle owns and keeps the Win32 reader thread handle valid.
            // Retry until the reader has exited to cover a stop racing the start of ReadConsole.
            unsafe { CancelSynchronousIo(self.thread.as_raw_handle()) };
            std::thread::park_timeout(Duration::from_millis(1));
        }
    }
}
