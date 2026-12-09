//! Readiness for redirected stdin without consuming a pipe's pending data.

use std::os::windows::io::{AsRawHandle, RawHandle};
use std::ptr;

const FILE_TYPE_DISK: u32 = 1;
const FILE_TYPE_PIPE: u32 = 3;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetFileType(file: RawHandle) -> u32;
    fn PeekNamedPipe(
        pipe: RawHandle,
        buffer: *mut std::ffi::c_void,
        buffer_size: u32,
        bytes_read: *mut u32,
        bytes_available: *mut u32,
        bytes_left: *mut u32,
    ) -> i32;
}

pub(super) fn poll_stdin() -> bool {
    let stdin = std::io::stdin().lock();
    let handle = stdin.as_raw_handle();
    // SAFETY: The handle belongs to the locked stdin. Neither call closes or consumes it.
    match unsafe { GetFileType(handle) } {
        FILE_TYPE_DISK => true,
        FILE_TYPE_PIPE => {
            let mut available = 0;
            // SAFETY: Only bytes_available is an output pointer; all other outputs are optional.
            let ok = unsafe {
                PeekNamedPipe(
                    handle,
                    ptr::null_mut(),
                    0,
                    ptr::null_mut(),
                    &mut available,
                    ptr::null_mut(),
                )
            };
            available > 0
                || (ok == 0
                    && std::io::Error::last_os_error().kind() == std::io::ErrorKind::BrokenPipe)
        }
        // Console input is line-buffered. The prompt worker reads it when an answer is expected.
        _ => false,
    }
}
