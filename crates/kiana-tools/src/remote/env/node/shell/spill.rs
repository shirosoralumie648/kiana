use super::*;

/// 一次 `exec` 的 spill 状态。
///
/// 状态机很简单但有两个不变量：
/// - 阈值未越过时，原始输出块只进入 `prefix`；`started` 一置位就不再回退，即使随后
///   创建/写入失败也不会重试（错误已记录，后续块只做解码与回调）。
/// - `error` 保存**第一个**失败：`fail` 在已有错误时直接返回，避免后续错误覆盖根因。
pub(super) struct SpillState {
    pub(super) started: bool,
    pub(super) path: Option<String>,
    file: Option<tokio::fs::File>,
    pub(super) prefix: Vec<Vec<u8>>,
    pub(super) seen_bytes: usize,
    pub(super) seen_newlines: usize,
    pub(super) error: Option<ExecutionError>,
}

impl SpillState {
    pub(super) fn new() -> Self {
        SpillState {
            started: false,
            path: None,
            file: None,
            prefix: Vec::new(),
            seen_bytes: 0,
            seen_newlines: 0,
            error: None,
        }
    }

    fn fail(&mut self, message: String, cause: Option<Arc<dyn std::error::Error + Send + Sync>>) {
        if self.error.is_some() {
            return;
        }
        let mut error = ExecutionError::new(
            ExecutionErrorCode::Unknown,
            format!("Failed to preserve complete shell output: {message}"),
        );
        if let Some(cause) = cause {
            error = error.with_cause(cause);
        }
        self.error = Some(error);
    }

    /// `createWriteStream(spillPath, ...)` 的打开失败：Node 的 `fs.open` 错误带路径
    /// （`ENOENT: no such file or directory, open '<spillPath>'`）。
    fn fail_open(&mut self, error: &std::io::Error, path: &str) {
        self.fail(
            node_io_message(error, "open", Some(path), None),
            Some(io_error_cause(error)),
        );
    }

    /// 已打开句柄上的写入失败：Node 的 `fs.write` 错误不带路径（`, write`）。
    fn fail_io(&mut self, error: &std::io::Error) {
        self.fail(
            node_io_message(error, "write", None, None),
            Some(io_error_cause(error)),
        );
    }
}

impl NodeExecutionEnv {
    /// spill 文件走 `create_temp_file`：名字是 `kiana-output-<uuid>.log`，放在新建的
    /// 临时目录里：Unix 上以 0700 创建，非 Unix 分支只调用 `std::fs::create_dir`、不设置
    /// 0700（Windows 上目录权限由父目录 ACL 决定）；见 `create_private_dir`。
    async fn create_spill_file(&self, context: &dyn Context) -> Result<String, FileError> {
        #[cfg(test)]
        if let Some(factory) = &self.spill_temp_file {
            return factory();
        }
        self.create_temp_file(
            Some(&CreateTempFileOptions {
                prefix: Some("kiana-output-".to_owned()),
                suffix: Some(".log".to_owned()),
            }),
            context,
        )
        .await
    }

    /// `startSpill(chunk)`：首次调用创建临时文件，然后按顺序写入。
    ///
    /// 打开模式是 `append + create`，对应 TS `createWriteStream` 的 `{ flags: "a" }`。
    /// 创建临时文件（含 mkdtemp 目录）或打开失败时立刻 `kill_process_tree(pid)`：命令本身
    /// 继续跑下去只会产生无法保存的输出，不如按失败收场。
    pub(super) async fn start_spill(
        &self,
        spill: &mut SpillState,
        context: &dyn Context,
        chunk: &[u8],
        pid: Option<u32>,
    ) {
        if spill.file.is_some() {
            Self::write_spill(spill, chunk, pid).await;
            return;
        }
        if spill.started {
            // 创建曾失败：不再重试（TS 里 `spillStart` 已定义，chunk 只入队）。
            return;
        }
        spill.started = true;
        match self.create_spill_file(context).await {
            Ok(path) => {
                spill.path = Some(path.clone());
                match tokio::fs::OpenOptions::new()
                    .append(true)
                    .create(true)
                    .open(&path)
                    .await
                {
                    Ok(file) => {
                        spill.file = Some(file);
                        Self::write_spill(spill, chunk, pid).await;
                    }
                    Err(error) => {
                        spill.fail_open(&error, &path);
                        kill_process_tree(pid);
                    }
                }
            }
            Err(error) => {
                spill.fail(error.to_string(), error.cause.clone());
                kill_process_tree(pid);
            }
        }
    }

    pub(super) async fn write_spill(spill: &mut SpillState, chunk: &[u8], pid: Option<u32>) {
        if spill.error.is_some() || chunk.is_empty() {
            return;
        }
        let Some(file) = spill.file.as_mut() else {
            return;
        };
        if let Err(error) = file.write_all(chunk).await {
            spill.fail_io(&error);
            kill_process_tree(pid);
        }
    }

    /// `finishSpill()`。
    pub(super) async fn finish_spill(spill: &mut SpillState) {
        if spill.error.is_some() {
            return;
        }
        let Some(file) = spill.file.as_mut() else {
            return;
        };
        if let Err(error) = file.flush().await {
            spill.fail_io(&error);
        }
    }
}
