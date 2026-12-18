//! Shared access to the bounded task output stream.

use super::*;

impl TaskOutputHandle {
    /// 测试用：直接包装一个已打开的输出文件。
    #[cfg(test)]
    pub(crate) fn from_output(output: BackgroundTaskOutput) -> Self {
        Self {
            inner: Arc::new(Mutex::new(output)),
        }
    }

    /// 追加文本。
    pub fn append(&self, text: &str) -> Result<AppendOutcome, BackgroundTaskError> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .append(text)
            .map_err(BackgroundTaskError::Io)
    }

    /// 输出路径。
    pub fn path(&self) -> PathBuf {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .path()
            .to_path_buf()
    }

    /// 已写字节数。
    pub fn written(&self) -> u64 {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .written()
    }

    /// 是否截断。
    pub fn is_truncated(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_truncated()
    }
}
