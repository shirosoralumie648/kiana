//! 为 `--output-last-message` 绑定输出文件，只在成功轮次覆盖内容。

use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Seek, SeekFrom, Write};
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::PathBuf;

use serde_json::Value;

/// An invalid destination or I/O failure when writing the last assistant message.
#[derive(Debug, thiserror::Error)]
pub enum LastMessageError {
    #[error("Failed to open --output-last-message file {}: {detail}", path.display())]
    Open {
        path: PathBuf,
        #[source]
        detail: io::Error,
    },
    #[error("Failed to write --output-last-message file {}: {detail}", path.display())]
    Write {
        path: PathBuf,
        #[source]
        detail: io::Error,
    },
}

impl LastMessageError {
    /// 返回供命令行写入标准错误的诊断文本。
    pub fn error_line(&self) -> String {
        format!("Error: {self}")
    }
}

/// Carries the warning returned when a successful turn has no content to export.
#[derive(Debug)]
pub struct LastMessageWriteOutcome {
    pub warning: Option<String>,
}

/// Writes the selected final assistant content to the configured destination.
#[derive(Debug)]
pub struct LastMessageWriter {
    path: PathBuf,
    file: File,
    #[cfg(unix)]
    identity: (u64, u64),
}

impl LastMessageWriter {
    /// 启动时打开文件，保留旧内容，直到调用方提交成功轮次的内容。
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, LastMessageError> {
        let path = path.into();
        let open_error = |detail| LastMessageError::Open {
            path: path.clone(),
            detail,
        };
        if path.as_os_str().is_empty() {
            return Err(open_error(io::Error::new(
                io::ErrorKind::InvalidInput,
                "output path is empty",
            )));
        }

        // 先排除已有的链接和特殊文件，再检查实际打开的文件描述符。
        match fs::symlink_metadata(&path) {
            Ok(metadata) => validate_file(&metadata).map_err(open_error)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(open_error(error)),
        }

        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(false);
        #[cfg(unix)]
        options
            .mode(0o600)
            .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK);
        let file = options.open(&path).map_err(|detail| {
            #[cfg(unix)]
            let detail = match detail.raw_os_error() {
                Some(libc::ELOOP) => io::Error::other("output path is a symbolic link"),
                Some(libc::EISDIR | libc::ENXIO) => regular_file_error(),
                _ => detail,
            };
            open_error(detail)
        })?;
        let metadata = file.metadata().map_err(open_error)?;
        validate_file(&metadata).map_err(open_error)?;

        Ok(Self {
            path,
            file,
            #[cfg(unix)]
            identity: (metadata.dev(), metadata.ino()),
        })
    }

    /// Prefers nonempty assistant text and otherwise serializes non-null structured output.
    pub fn select_content(
        last_assistant_text: Option<&str>,
        structured_output: Option<&Value>,
    ) -> Option<String> {
        if let Some(text) = last_assistant_text.filter(|text| !text.is_empty()) {
            return Some(text.to_owned());
        }
        structured_output
            .filter(|value| !value.is_null())
            .map(|value| {
                kiana_json::js_object::stringify(&kiana_json::normalize_numbers(value.clone()))
            })
    }

    /// 覆盖上一次内容，不附加换行，并在没有内容时返回警告。
    pub fn write_for_success(
        &mut self,
        last_assistant_text: Option<&str>,
        structured_output: Option<&Value>,
    ) -> Result<LastMessageWriteOutcome, LastMessageError> {
        let content = Self::select_content(last_assistant_text, structured_output);
        let write_error = |detail| LastMessageError::Write {
            path: self.path.clone(),
            detail,
        };

        // 截断前发现替换时，原文件和替换后的文件都保持原样。
        #[cfg(unix)]
        self.verify_output_path().map_err(write_error)?;
        self.file.set_len(0).map_err(write_error)?;
        self.file.seek(SeekFrom::Start(0)).map_err(write_error)?;
        self.file
            .write_all(content.as_deref().unwrap_or_default().as_bytes())
            .map_err(write_error)?;
        self.file.flush().map_err(write_error)?;
        #[cfg(unix)]
        self.verify_output_path().map_err(write_error)?;

        let warning = content.is_none().then(|| {
            format!(
                "Warning: no last agent message; wrote empty content to {}",
                self.path.display()
            )
        });
        Ok(LastMessageWriteOutcome { warning })
    }

    #[cfg(unix)]
    fn verify_output_path(&self) -> io::Result<()> {
        let replaced = || io::Error::other("output path was replaced");
        let metadata = fs::symlink_metadata(&self.path).map_err(|_| replaced())?;
        if !metadata.is_file() || (metadata.dev(), metadata.ino()) != self.identity {
            return Err(replaced());
        }
        validate_file(&metadata)
    }
}

fn validate_file(metadata: &Metadata) -> io::Result<()> {
    if metadata.is_symlink() {
        return Err(io::Error::other("output path is a symbolic link"));
    }
    if !metadata.is_file() {
        return Err(regular_file_error());
    }
    #[cfg(unix)]
    if metadata.nlink() > 1 {
        return Err(io::Error::other("output file has multiple hard links"));
    }
    Ok(())
}

fn regular_file_error() -> io::Error {
    io::Error::other("output path must be a regular file")
}
