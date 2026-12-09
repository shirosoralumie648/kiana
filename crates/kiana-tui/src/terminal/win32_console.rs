//! Win32 console mode management, including builds without native clipboard support.

use std::ffi::c_void;

const ENABLE_WINDOW_INPUT: u32 = 0x0008;
const ENABLE_VIRTUAL_TERMINAL_INPUT: u32 = 0x0200;
const ENABLE_PROCESSED_OUTPUT: u32 = 0x0001;
const ENABLE_VIRTUAL_TERMINAL_PROCESSING: u32 = 0x0004;
const STD_INPUT_HANDLE: u32 = -10i32 as u32;
const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
const INVALID_HANDLE_VALUE: *mut c_void = -1isize as *mut c_void;

pub(super) const WAIT_OBJECT_0: u32 = 0;

unsafe extern "system" {
    fn GetStdHandle(handle: u32) -> *mut c_void;
    fn GetConsoleMode(handle: *mut c_void, mode: *mut u32) -> i32;
    fn SetConsoleMode(handle: *mut c_void, mode: u32) -> i32;
    pub(super) fn WaitForSingleObject(handle: *mut c_void, milliseconds: u32) -> u32;
}

/// A snapshot of a console handle and its original DWORD mode.
pub(super) struct SavedMode {
    handle: *mut c_void,
    original: u32,
}

impl SavedMode {
    pub(super) fn enable_vt_output() -> Option<Self> {
        let output = Self::read(STD_OUTPUT_HANDLE)?;
        let updated =
            output.original | ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING;
        (updated == output.original || output.set(updated)).then_some(output)
    }

    pub(super) fn enable_raw_input() -> Option<Self> {
        let input = Self::read(STD_INPUT_HANDLE)?;
        // Turn off line, echo and processed input; Ctrl+C then arrives as input data.
        (input.set(ENABLE_WINDOW_INPUT | ENABLE_VIRTUAL_TERMINAL_INPUT)
            || input.set(ENABLE_WINDOW_INPUT))
        .then_some(input)
    }

    fn read(which: u32) -> Option<Self> {
        let handle = console_handle(which)?;
        let mut original = 0;
        // SAFETY: `handle` is the process standard handle and `original` can hold a DWORD.
        (unsafe { GetConsoleMode(handle, &mut original) } != 0).then(|| Self { handle, original })
    }

    fn set(&self, mode: u32) -> bool {
        // SAFETY: SetConsoleMode accepts the handle from GetStdHandle and a DWORD bit mask.
        unsafe { SetConsoleMode(self.handle, mode) != 0 }
    }
}

impl Drop for SavedMode {
    fn drop(&mut self) {
        let _ = self.set(self.original);
    }
}

pub(super) fn stdin_console_handle() -> Option<*mut c_void> {
    console_handle(STD_INPUT_HANDLE)
}

pub(super) fn stdin_console_mode() -> Option<u32> {
    let mut mode = 0;
    let handle = stdin_console_handle()?;
    // SAFETY: `mode` points to writable memory for the original DWORD.
    (unsafe { GetConsoleMode(handle, &mut mode) } != 0).then_some(mode)
}

fn console_handle(which: u32) -> Option<*mut c_void> {
    // SAFETY: Querying a standard handle of the current process needs no pointer arguments.
    let handle = unsafe { GetStdHandle(which) };
    (!handle.is_null() && handle != INVALID_HANDLE_VALUE).then_some(handle)
}
