use std::fs::File;
use std::io;
use std::os::windows::io::{AsRawHandle, RawHandle};

#[derive(Default)]
#[repr(C)]
struct FileInformation {
    attributes: u32,
    creation_time: [u32; 2],
    last_access_time: [u32; 2],
    last_write_time: [u32; 2],
    volume_serial: u32,
    size_high: u32,
    size_low: u32,
    link_count: u32,
    index_high: u32,
    index_low: u32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetFileInformationByHandle(file: RawHandle, information: *mut FileInformation) -> i32;
}
#[link(name = "advapi32")]
unsafe extern "system" {
    fn GetKernelObjectSecurity(
        file: RawHandle,
        information: u32,
        descriptor: *mut core::ffi::c_void,
        length: u32,
        needed: *mut u32,
    ) -> i32;
}

pub(super) fn link_count(file: &File) -> io::Result<u32> {
    let mut info = FileInformation::default();
    // SAFETY: the handle is live and info is writable for the duration of the call.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info.link_count)
}

pub(super) fn security_descriptor(file: &File) -> io::Result<Vec<u32>> {
    // Owner, group, DACL, mandatory label, resource attributes and policy scope. Comparing the requested
    // self-relative fields is intentionally conservative, including flags.
    const INFORMATION: u32 = 0x1 | 0x2 | 0x4 | 0x10 | 0x20 | 0x40;
    let mut needed = 0;
    // SAFETY: a null buffer with zero size requests the required size.
    unsafe {
        GetKernelObjectSecurity(
            file.as_raw_handle(),
            INFORMATION,
            core::ptr::null_mut(),
            0,
            &mut needed,
        )
    };
    if needed == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut descriptor = vec![0u32; (needed as usize).div_ceil(4)];
    // SAFETY: descriptor is aligned and has at least needed writable bytes.
    if unsafe {
        GetKernelObjectSecurity(
            file.as_raw_handle(),
            INFORMATION,
            descriptor.as_mut_ptr().cast(),
            needed,
            &mut needed,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(descriptor)
}
