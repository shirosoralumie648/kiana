//! Windows pseudoconsole with one non-inheritable Job Object per terminal.

use super::PtyRequest;
use crate::sys::{self, Job};
use std::ffi::c_void;
use std::fs::File;
use std::io;
use std::mem::{size_of, size_of_val, transmute};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::ExitStatusExt;
use std::process::ExitStatus;
use std::ptr::{null, null_mut};
use std::sync::{Arc, OnceLock};
use windows_sys::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Console::{COORD, HPCON};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
    EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList,
    LPPROC_THREAD_ATTRIBUTE_LIST, PROC_THREAD_ATTRIBUTE_JOB_LIST,
    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION, STARTUPINFOEXW, STARTUPINFOW,
    UpdateProcThreadAttribute, WaitForSingleObject,
};

type CreateConsole = unsafe extern "system" fn(COORD, HANDLE, HANDLE, u32, *mut HPCON) -> i32;
type ResizeConsole = unsafe extern "system" fn(HPCON, COORD) -> i32;
type CloseConsole = unsafe extern "system" fn(HPCON);
type ReleaseConsole = unsafe extern "system" fn(HPCON) -> i32;
type RawExport = unsafe extern "system" fn() -> isize;

struct ConsoleFunctions {
    create: CreateConsole,
    resize: ResizeConsole,
    close: CloseConsole,
    release: Option<ReleaseConsole>,
}

impl ConsoleFunctions {
    fn get() -> io::Result<&'static Self> {
        static FUNCTIONS: OnceLock<Option<ConsoleFunctions>> = OnceLock::new();
        FUNCTIONS.get_or_init(Self::load).as_ref().ok_or_else(|| {
            io::Error::new(io::ErrorKind::Unsupported, "Windows ConPTY is unavailable")
        })
    }

    fn load() -> Option<Self> {
        // SAFETY: kernel32 remains loaded for this process. Its exports use the declared Win32 ABI.
        unsafe {
            let module = GetModuleHandleA(c"kernel32.dll".as_ptr().cast());
            if module.is_null() {
                return None;
            }
            let resolve = |name: &std::ffi::CStr| GetProcAddress(module, name.as_ptr().cast());
            Some(Self {
                create: transmute::<RawExport, CreateConsole>(resolve(c"CreatePseudoConsole")?),
                resize: transmute::<RawExport, ResizeConsole>(resolve(c"ResizePseudoConsole")?),
                close: transmute::<RawExport, CloseConsole>(resolve(c"ClosePseudoConsole")?),
                release: resolve(c"ReleasePseudoConsole")
                    .map(|address| transmute::<RawExport, ReleaseConsole>(address)),
            })
        }
    }
}

pub(super) struct PseudoConsole {
    handle: HPCON,
    functions: &'static ConsoleFunctions,
}

pub(super) fn probe() -> io::Result<()> {
    ConsoleFunctions::get().map(|_| ())
}

impl Drop for PseudoConsole {
    fn drop(&mut self) {
        // SAFETY: this object owns the live HPCON. The host output pipe is closed before drop.
        unsafe { (self.functions.close)(self.handle) };
    }
}

fn check_hresult(result: i32) -> io::Result<()> {
    if result < 0 {
        return Err(io::Error::other(format!(
            "ConPTY error {:#010x}",
            result as u32
        )));
    }
    Ok(())
}

fn dimensions(cols: u16, rows: u16) -> COORD {
    COORD {
        X: cols as i16,
        Y: rows as i16,
    }
}

pub(super) fn set_size(console: &PseudoConsole, cols: u16, rows: u16) -> io::Result<()> {
    // SAFETY: console owns the handle throughout this call, and dimensions were validated.
    check_hresult(unsafe { (console.functions.resize)(console.handle, dimensions(cols, rows)) })
}

fn pipe() -> io::Result<(File, File)> {
    let mut read = null_mut();
    let mut write = null_mut();
    // SAFETY: valid output pointers and null security attributes for non-inheritable handles.
    if unsafe { CreatePipe(&mut read, &mut write, null(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: both handles are newly owned and each is transferred to a single File.
    Ok(unsafe { (File::from_raw_handle(read), File::from_raw_handle(write)) })
}

struct Attributes(Vec<usize>);

impl Attributes {
    fn new() -> io::Result<Self> {
        let mut bytes = 0;
        // SAFETY: null list requests its size; bytes is a writable size_t.
        unsafe { InitializeProcThreadAttributeList(null_mut(), 2, 0, &mut bytes) };
        if bytes == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut storage = vec![0usize; bytes.div_ceil(size_of::<usize>())];
        // SAFETY: storage is aligned and covers at least bytes bytes.
        if unsafe {
            InitializeProcThreadAttributeList(storage.as_mut_ptr().cast(), 2, 0, &mut bytes)
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(storage))
    }

    fn as_ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.0.as_mut_ptr().cast()
    }

    /// The attribute value must remain valid until the list is destroyed.
    unsafe fn set(&mut self, key: u32, value: *const c_void, size: usize) -> io::Result<()> {
        // SAFETY: the caller supplies the attribute type and keeps its value live.
        if unsafe {
            UpdateProcThreadAttribute(
                self.as_ptr(),
                0,
                key as usize,
                value,
                size,
                null_mut(),
                null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: the list was initialized in this allocation and has not moved within it.
        unsafe { DeleteProcThreadAttributeList(self.as_ptr()) };
    }
}

pub(super) struct PtyChild {
    process: OwnedHandle,
    id: u32,
}

impl PtyChild {
    pub(super) fn id(&self) -> u32 {
        self.id
    }

    pub(super) fn wait(&mut self) -> io::Result<ExitStatus> {
        let handle = self.process.as_raw_handle();
        // SAFETY: the process handle is owned for the duration of this wait.
        if unsafe { WaitForSingleObject(handle, INFINITE) } != WAIT_OBJECT_0 {
            return Err(io::Error::last_os_error());
        }
        let mut code = 0;
        // SAFETY: code is writable, and the signaled handle guarantees the process has exited.
        if unsafe { GetExitCodeProcess(handle, &mut code) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(ExitStatus::from_raw(code))
    }
}

pub(super) struct Spawned {
    // Closing the host pipe endpoints first also makes dropping an unconsumed spawn safe.
    pub(super) input: File,
    pub(super) output: File,
    pub(super) child: PtyChild,
    pub(super) job: Job,
    pub(super) terminal: Arc<PseudoConsole>,
}

pub(crate) fn default_program(_env: &serde_json::Map<String, serde_json::Value>) -> String {
    std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into())
}

pub(super) fn spawn(request: &PtyRequest, program: &str) -> io::Result<Spawned> {
    let functions = ConsoleFunctions::get()?;
    let job = Job::new()?;
    let (console_input, input) = pipe()?;
    let (output, console_output) = pipe()?;
    let mut handle = 0;
    // SAFETY: both pipe handles are valid synchronous endpoints and handle is writable.
    check_hresult(unsafe {
        (functions.create)(
            dimensions(request.cols, request.rows),
            console_input.as_raw_handle(),
            console_output.as_raw_handle(),
            0,
            &mut handle,
        )
    })?;
    let terminal = PseudoConsole { handle, functions };
    let spawned = spawn_child(request, program, &terminal, &job);
    drop(console_input);
    drop(console_output);
    match spawned {
        Ok(child) => {
            if let Some(release) = functions.release {
                // SAFETY: the attached child is launched and terminal retains the console handle.
                // When supported, release allows output EOF after the last console client exits.
                unsafe { release(terminal.handle) };
            }
            Ok(Spawned {
                input,
                output,
                child,
                job,
                terminal: Arc::new(terminal),
            })
        }
        Err(error) => {
            // Older Windows waits for pending console output on ClosePseudoConsole.
            drop(output);
            drop(input);
            Err(error)
        }
    }
}

fn spawn_child(
    request: &PtyRequest,
    program: &str,
    console: &PseudoConsole,
    job: &Job,
) -> io::Result<PtyChild> {
    let args = request.argv.as_deref().map_or(&[][..], |argv| &argv[1..]);
    let program = sys::resolve_program(program, &request.cwd, &request.env)
        .map_err(|error| io::Error::other(error.message))?;
    let line = std::iter::once(&program)
        .chain(args)
        .map(|argument| sys::quote_argument(argument))
        .collect::<Vec<_>>()
        .join(" ");
    let application = wide(&program)?;
    let mut line = wide(&line)?;
    let cwd = wide(&request.cwd)?;
    let environment = sys::environment_block(&request.env, request.inherit_env)?;
    let jobs = [job.handle()];
    let mut attributes = Attributes::new()?;
    // SAFETY: jobs and console outlive the attribute list and CreateProcessW.
    unsafe {
        attributes.set(
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
            console.handle as *const c_void,
            size_of::<HPCON>(),
        )?;
        attributes.set(
            PROC_THREAD_ATTRIBUTE_JOB_LIST,
            jobs.as_ptr().cast(),
            size_of_val(&jobs),
        )?;
    }
    let startup = STARTUPINFOEXW {
        StartupInfo: STARTUPINFOW {
            cb: size_of::<STARTUPINFOEXW>() as u32,
            ..Default::default()
        },
        lpAttributeList: attributes.as_ptr(),
    };
    let mut process = PROCESS_INFORMATION::default();
    // SAFETY: the strings and environment are UTF-16 terminated, startup and its attributes are
    // live, and process is writable. Windows binds the child to the Job during creation.
    if unsafe {
        CreateProcessW(
            application.as_ptr(),
            line.as_mut_ptr(),
            null(),
            null(),
            0,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
            environment.as_ptr().cast(),
            cwd.as_ptr(),
            &startup.StartupInfo,
            &mut process,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CreateProcess returned an owned thread handle.
    let _thread = unsafe { OwnedHandle::from_raw_handle(process.hThread) };
    // SAFETY: CreateProcess returned a separate owned process handle.
    let handle = unsafe { OwnedHandle::from_raw_handle(process.hProcess) };
    Ok(PtyChild {
        process: handle,
        id: process.dwProcessId,
    })
}

fn wide(text: &str) -> io::Result<Vec<u16>> {
    if text.contains('\0') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "unexpected NUL",
        ));
    }
    Ok(text.encode_utf16().chain([0]).collect())
}
