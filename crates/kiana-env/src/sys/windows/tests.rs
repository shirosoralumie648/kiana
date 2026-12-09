use super::{quote_argument, spawn};
use std::os::windows::io::AsRawHandle;
use std::process::{Command, Stdio};
use windows_sys::Win32::System::JobObjects::{
    IsProcessInJob, JOB_OBJECT_LIMIT_BREAKAWAY_OK, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, QueryInformationJobObject,
};

#[test]
fn quotes_arguments_like_libuv() {
    assert_eq!(quote_argument(""), "\"\"");
    assert_eq!(quote_argument("plain"), "plain");
    assert_eq!(quote_argument("a b"), "\"a b\"");
    assert_eq!(quote_argument("*.txt"), "*.txt");
    assert_eq!(quote_argument("say \"hi\""), "\"say \\\"hi\\\"\"");
    assert_eq!(
        quote_argument("C:\\dir with space\\"),
        "\"C:\\dir with space\\\\\""
    );
    assert_eq!(quote_argument("a\\\\b c"), "\"a\\\\b c\"");
}

#[test]
fn exec_job_contains_only_its_child_and_disallows_breakaway() {
    let cmd = std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into());
    let mut command = Command::new(cmd);
    command
        .args(["/d", "/c", "set /p WORD="])
        .stdin(Stdio::piped());
    let (mut first, first_job) = spawn(&mut command).unwrap();
    let (mut second, second_job) = spawn(&mut command).unwrap();

    let mut in_job = 0;
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    // SAFETY: the live job and process handles, and writable output buffers, remain valid.
    unsafe {
        assert_ne!(
            IsProcessInJob(first.as_raw_handle(), first_job.handle(), &mut in_job),
            0
        );
        assert_ne!(in_job, 0);
        assert_ne!(
            IsProcessInJob(second.as_raw_handle(), first_job.handle(), &mut in_job),
            0
        );
        assert_eq!(in_job, 0);
        assert_ne!(
            QueryInformationJobObject(
                first_job.handle(),
                JobObjectExtendedLimitInformation,
                std::ptr::from_mut(&mut limits).cast(),
                std::mem::size_of_val(&limits) as u32,
                std::ptr::null_mut(),
            ),
            0,
        );
    }
    let flags = limits.BasicLimitInformation.LimitFlags;
    assert_ne!(flags & JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, 0);
    assert_eq!(
        flags & (JOB_OBJECT_LIMIT_BREAKAWAY_OK | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK),
        0
    );

    first_job.terminate().unwrap();
    assert_eq!(first.wait().unwrap().code(), Some(1));
    assert!(second.try_wait().unwrap().is_none());
    drop(second_job);
    assert!(!second.wait().unwrap().success());
}
