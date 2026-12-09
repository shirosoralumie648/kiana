use std::{
    io,
    path::PathBuf,
    process::{Command, Output},
};

use kiana_session_core::work_protocol::errors::{ErrorCode, ProtocolError};

pub(crate) fn pick_folder() -> Result<Option<PathBuf>, ProtocolError> {
    let output = open_dialog().map_err(|error| {
        let code = if error.kind() == io::ErrorKind::NotFound {
            ErrorCode::NotImplemented
        } else {
            ErrorCode::Invalid
        };
        ProtocolError::new(code)
    })?;
    if !output.status.success() {
        if !cfg!(target_os = "macos") && !cfg!(windows) && output.status.code() == Some(1) {
            return Ok(None);
        }
        return Err(ProtocolError::new(ErrorCode::Invalid));
    }
    let bytes = if cfg!(windows) {
        &output.stdout
    } else {
        output.stdout.strip_suffix(b"\n").unwrap_or(&output.stdout)
    };
    if bytes.is_empty() {
        return Ok(None);
    }
    let path = PathBuf::from(
        std::str::from_utf8(bytes).map_err(|_| ProtocolError::new(ErrorCode::Invalid))?,
    );
    if path.is_absolute() && path.is_dir() {
        Ok(Some(path))
    } else {
        Err(ProtocolError::new(ErrorCode::NotFound))
    }
}

#[cfg(target_os = "macos")]
fn open_dialog() -> io::Result<Output> {
    Command::new("/usr/bin/osascript")
        .args([
            "-e",
            r#"try
    return POSIX path of (choose folder with prompt "Open Workspace")
on error number -128
    return ""
end try"#,
        ])
        .output()
}

#[cfg(windows)]
fn open_dialog() -> io::Result<Output> {
    use std::os::windows::process::CommandExt;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    Command::new("powershell.exe")
        .creation_flags(CREATE_NO_WINDOW)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Sta",
            "-Command",
            r#"
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
$dialog = [System.Windows.Forms.FolderBrowserDialog]::new()
try {
    $dialog.Description = 'Open Workspace'
    if ($dialog.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {
        [Console]::Write($dialog.SelectedPath)
    }
} finally {
    $dialog.Dispose()
}"#,
        ])
        .output()
}

#[cfg(not(any(target_os = "macos", windows)))]
fn open_dialog() -> io::Result<Output> {
    match Command::new("zenity")
        .args(["--file-selection", "--directory", "--title=Open Workspace"])
        .output()
    {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Command::new("kdialog")
            .args(["--title", "Open Workspace", "--getexistingdirectory", "."])
            .output(),
        output => output,
    }
}
