//! Native folder and update-package pickers used by the desktop shell.

use std::{
    io,
    path::PathBuf,
    process::{Command, Output},
};

use kiana_session_core::work_protocol::errors::{ErrorCode, ProtocolError};

pub(crate) fn pick_folder() -> Result<Option<PathBuf>, ProtocolError> {
    pick_path(Dialog::Folder)
}

pub(crate) fn pick_update_file() -> Result<Option<PathBuf>, ProtocolError> {
    pick_path(Dialog::UpdateFile)
}

#[derive(Clone, Copy)]
enum Dialog {
    Folder,
    UpdateFile,
}

fn pick_path(dialog: Dialog) -> Result<Option<PathBuf>, ProtocolError> {
    read_selection(open_dialog(dialog), dialog)
}

fn read_selection(
    output: io::Result<Output>,
    dialog: Dialog,
) -> Result<Option<PathBuf>, ProtocolError> {
    let output = output.map_err(|error| {
        let code = if error.kind() == io::ErrorKind::NotFound {
            ErrorCode::NotImplemented
        } else {
            ErrorCode::Invalid
        };
        ProtocolError::new(code)
    })?;
    if !output.status.success() {
        if cfg!(not(any(target_os = "macos", windows)))
            && output.status.code() == Some(1)
            && output.stderr.is_empty()
        {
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
    if path.is_absolute()
        && match dialog {
            Dialog::Folder => path.is_dir(),
            Dialog::UpdateFile => path.is_file(),
        }
    {
        Ok(Some(path))
    } else {
        Err(ProtocolError::new(ErrorCode::NotFound))
    }
}

#[cfg(target_os = "macos")]
fn open_dialog(dialog: Dialog) -> io::Result<Output> {
    let selection = match dialog {
        Dialog::Folder => "choose folder with prompt \"Open Workspace\"",
        Dialog::UpdateFile => {
            "choose file with prompt \"Verify Update Package\" of type {\"public.json\"}"
        }
    };
    Command::new("/usr/bin/osascript")
        .args([
            "-e",
            &format!(
                r#"try
    return POSIX path of ({selection})
on error number -128
    return ""
end try"#
            ),
        ])
        .output()
}

#[cfg(windows)]
fn open_dialog(dialog: Dialog) -> io::Result<Output> {
    use std::os::windows::process::CommandExt;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let (setup, selected_path) = match dialog {
        Dialog::Folder => (
            r#"
$dialog = [System.Windows.Forms.FolderBrowserDialog]::new()
$dialog.Description = 'Open Workspace'
"#,
            "$dialog.SelectedPath",
        ),
        Dialog::UpdateFile => (
            r#"
$dialog = [System.Windows.Forms.OpenFileDialog]::new()
$dialog.Title = 'Verify Update Package'
$dialog.Filter = 'Update JSON (*.json)|*.json'
"#,
            "$dialog.FileName",
        ),
    };
    Command::new("powershell.exe")
        .creation_flags(CREATE_NO_WINDOW)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Sta",
            "-Command",
            &format!(
                r#"
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
{setup}
try {{
    if ($dialog.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {{
        [Console]::Write({selected_path})
    }}
}} finally {{
    $dialog.Dispose()
}}"#
            ),
        ])
        .output()
}

#[cfg(not(any(target_os = "macos", windows)))]
fn open_dialog(dialog: Dialog) -> io::Result<Output> {
    require_display(
        std::env::var_os("DISPLAY").as_deref(),
        std::env::var_os("WAYLAND_DISPLAY").as_deref(),
    )?;
    let (title, zenity_option, kdialog_options): (&str, &str, &[&str]) = match dialog {
        Dialog::Folder => (
            "Open Workspace",
            "--directory",
            &["--getexistingdirectory", "."],
        ),
        Dialog::UpdateFile => (
            "Verify Update Package",
            "--file-filter=Update JSON | *.json",
            &["--getopenfilename", ".", "*.json"],
        ),
    };
    match Command::new("zenity")
        .args(["--file-selection", "--title", title, zenity_option])
        .output()
    {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Command::new("kdialog")
            .args(["--title", title])
            .args(kdialog_options)
            .output(),
        output => output,
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
fn require_display(
    display: Option<&std::ffi::OsStr>,
    wayland_display: Option<&std::ffi::OsStr>,
) -> io::Result<()> {
    if [display, wayland_display]
        .into_iter()
        .flatten()
        .any(|value| !value.is_empty())
    {
        Ok(())
    } else {
        Err(io::Error::from(io::ErrorKind::NotConnected))
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::{ffi::OsStr, os::unix::process::ExitStatusExt, process::ExitStatus};

    use super::*;

    #[test]
    fn folder_picker_treats_only_a_silent_exit_one_as_cancellation() {
        let output = |code, stderr: &[u8]| {
            Ok(Output {
                status: ExitStatus::from_raw(code << 8),
                stdout: Vec::new(),
                stderr: stderr.to_vec(),
            })
        };
        assert_eq!(
            read_selection(output(1, b""), Dialog::Folder).unwrap(),
            None
        );
        for failure in [output(1, b"cannot open display"), output(2, b"")] {
            assert_eq!(
                read_selection(failure, Dialog::Folder).unwrap_err().code,
                ErrorCode::Invalid
            );
        }
    }

    #[test]
    fn folder_picker_reports_headless_environment_as_an_error() {
        let error = require_display(Some(OsStr::new("")), None).unwrap_err();
        assert_eq!(
            read_selection(Err(error), Dialog::Folder).unwrap_err().code,
            ErrorCode::Invalid
        );
        assert!(require_display(Some(OsStr::new(":0")), None).is_ok());
        assert!(require_display(None, Some(OsStr::new("wayland-0"))).is_ok());
    }
}
