//! Built-in tool operations backed by one daemon connection.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use kiana_agent_core::types::BoxFuture;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::bash::{BashExecOptions, BashExecResult, BashOperationError, BashOperations};
use crate::edit::EditOperations;
use crate::file_mutation_queue::FileMutationQueue;
use crate::find::{FindGlobOptions, FindOperations};
use crate::grep::GrepOperations;
use crate::ls::LsOperations;
use crate::read::{ReadOperations, ToolOperationError, file_size_error};
use crate::write::WriteOperations;

use super::context::{AbortSignal, BACKGROUND_CONTEXT};
use super::env::{
    BoxError, CreateDirOptions, ExecutionError, ExecutionErrorCode, FileContent, FileError,
    FileErrorCode, FileInfo, FileKind, FileSystem, ListFilesOptions, Shell, ShellCommand,
    ShellExecOptions,
};
use super::{
    Connection, RemoteExecutionEnv, RemoteExecutionEnvOptions, RemoteInfo, RemoteSandboxPolicy,
};

/// A remote workspace's file and shell backends, with a queue shared by its mutations.
pub struct RemoteToolOperations {
    connection: Arc<Connection>,
    env: RemoteExecutionEnv,
    info: RemoteInfo,
    pub(crate) mutations: FileMutationQueue,
}

impl RemoteToolOperations {
    /// Open the transport, resolve the workspace on the daemon, and verify it is a directory.
    pub async fn connect(connection: Arc<Connection>, cwd: Option<&str>) -> Result<Self, BoxError> {
        let info = connection.info().await?;
        // The built-in path utilities use the client's path syntax.
        if info.separator != "/" || cfg!(windows) {
            return Err(Box::new(std::io::Error::other(
                "Remote workspace tools require POSIX paths on the client and daemon",
            )));
        }
        let env = RemoteExecutionEnv::new(RemoteExecutionEnvOptions::new(
            Arc::clone(&connection),
            format!("remote:{}", uuid::Uuid::new_v4()),
            &info.cwd,
        ));
        let cwd = env
            .canonical_path(cwd.unwrap_or("."), &BACKGROUND_CONTEXT)
            .await?;
        if env.file_info(&cwd, &BACKGROUND_CONTEXT).await?.kind != FileKind::Directory {
            return Err(Box::new(std::io::Error::other(format!(
                "Remote working directory is not a directory: {cwd}"
            ))));
        }
        let env = RemoteExecutionEnv::new(RemoteExecutionEnvOptions::new(
            Arc::clone(&connection),
            env.id(),
            cwd,
        ));
        Ok(Self {
            connection,
            env,
            info,
            mutations: FileMutationQueue::new(),
        })
    }

    /// Workspace directory as resolved by the daemon.
    pub fn cwd(&self) -> &str {
        self.env.cwd()
    }

    /// Resolve a permission argument using the same path rules as the daemon calls.
    pub fn permission_path(&self, path: &str) -> PathBuf {
        PathBuf::from(super::remote_env::resolve_path(
            &self.info,
            self.cwd(),
            path,
        ))
    }

    /// Close the transport and reap the daemon or SSH subprocess.
    pub async fn shutdown(&self) {
        self.connection.close_and_wait().await;
    }

    /// Initiate shutdown from a synchronous session disposal path.
    pub fn close(&self) {
        self.connection.close();
    }

    /// Build a shell backend for the session's current sandbox settings.
    pub fn bash_operations(&self, sandbox: Option<RemoteSandboxPolicy>) -> Arc<dyn BashOperations> {
        let options =
            RemoteExecutionEnvOptions::new(Arc::clone(&self.connection), self.env.id(), self.cwd());
        let env = match sandbox {
            Some(policy) => options.with_sandbox_policy(policy).build(),
            None => RemoteExecutionEnv::new(options),
        };
        Arc::new(RemoteBashOperations { env })
    }

    pub(crate) async fn resolve_path(&self, path: &str) -> Result<PathBuf, ToolOperationError> {
        self.env
            .absolute_path(path, &BACKGROUND_CONTEXT)
            .await
            .map(PathBuf::from)
            .map_err(operation_error)
    }

    pub(crate) async fn canonical_path(&self, path: &Path) -> Result<PathBuf, ToolOperationError> {
        self.env
            .canonical_path(&path.to_string_lossy(), &BACKGROUND_CONTEXT)
            .await
            .map(PathBuf::from)
            .map_err(operation_error)
    }

    /// Map protected policy paths from the local session workspace to the remote workspace.
    pub fn protected_paths(&self, policy: &kiana_sandbox::ExecutionPolicy) -> Vec<PathBuf> {
        let root = Path::new(self.cwd());
        policy
            .policy()
            .read_only_subpaths()
            .iter()
            .map(|path| root.join(path.strip_prefix(policy.cwd()).unwrap_or(path)))
            .collect()
    }

    pub(crate) fn check_mutation_policy(
        &self,
        policy: &kiana_sandbox::ExecutionPolicy,
        target: &Path,
    ) -> Result<(), ToolOperationError> {
        let sandbox = policy.policy();
        if sandbox.requires_sandbox() && sandbox.writable_roots().is_empty() {
            return Err(ToolOperationError::new("The session sandbox is read-only"));
        }
        if self
            .protected_paths(policy)
            .iter()
            .any(|path| target.starts_with(path))
        {
            return Err(ToolOperationError::new(format!(
                "The session sandbox protects this remote path: {}",
                target.display()
            )));
        }
        Ok(())
    }

    pub(crate) async fn write_target(&self, path: &Path) -> Result<PathBuf, ToolOperationError> {
        let mut missing = Vec::new();
        let mut current = path;
        let resolved = loop {
            match self
                .env
                .file_info(&current.to_string_lossy(), &BACKGROUND_CONTEXT)
                .await
            {
                Ok(info) if current == path && info.kind == FileKind::Symlink => {
                    return Err(ToolOperationError::new(
                        "Refusing to write through a remote symbolic link",
                    ));
                }
                Ok(_) => break self.canonical_path(current).await?,
                Err(error) if error.code == FileErrorCode::NotFound => {
                    let (Some(parent), Some(name)) = (current.parent(), current.file_name()) else {
                        return Err(operation_error(error));
                    };
                    missing.push(name);
                    current = parent;
                }
                Err(error) => return Err(operation_error(error)),
            }
        };
        let mut target = resolved;
        target.extend(missing.into_iter().rev());
        if !target.starts_with(self.cwd())
            || kiana_sandbox::DEFAULT_PROTECTED_SUBDIR_NAMES
                .iter()
                .any(|name| target.starts_with(Path::new(self.cwd()).join(name)))
        {
            return Err(ToolOperationError::new(format!(
                "Remote writes must stay inside the writable workspace: {}",
                self.cwd()
            )));
        }
        Ok(target)
    }

    pub(crate) async fn file_exists(&self, path: &Path) -> Result<bool, ToolOperationError> {
        match self
            .env
            .file_info(&path.to_string_lossy(), &BACKGROUND_CONTEXT)
            .await
        {
            Ok(info) => Ok(info.kind == FileKind::File),
            Err(error) if error.code == FileErrorCode::NotFound => Ok(false),
            Err(error) => Err(operation_error(error)),
        }
    }

    async fn stat(&self, path: &Path) -> Result<FileInfo, ToolOperationError> {
        let path = self.canonical_path(path).await?;
        self.env
            .file_info(&path.to_string_lossy(), &BACKGROUND_CONTEXT)
            .await
            .map_err(operation_error)
    }

    async fn bounded_read(
        &self,
        path: &Path,
        max_bytes: u64,
        prefix: bool,
    ) -> Result<Vec<u8>, ToolOperationError> {
        let reader = self
            .env
            .open_binary_reader(&path.to_string_lossy(), None, &BACKGROUND_CONTEXT)
            .await
            .map_err(operation_error)?;
        let result = async {
            let size = reader
                .info(&BACKGROUND_CONTEXT)
                .await
                .map_err(operation_error)?
                .size;
            if !prefix && size > max_bytes {
                return Err(file_size_error(size, max_bytes));
            }
            let bytes = reader
                .read(
                    0,
                    max_bytes.saturating_add(u64::from(!prefix)) as usize,
                    &BACKGROUND_CONTEXT,
                )
                .await
                .map_err(operation_error)?;
            if !prefix && bytes.len() as u64 > max_bytes {
                return Err(file_size_error(bytes.len() as u64, max_bytes));
            }
            Ok(bytes)
        }
        .await;
        reader.close(&BACKGROUND_CONTEXT).await;
        result
    }

    pub(crate) async fn grep(
        &self,
        args: Vec<String>,
        signal: &AbortSignal,
        callback: super::env::OutputCallback,
    ) -> Result<i32, ExecutionError> {
        let command = ShellCommand::Argv(std::iter::once("rg".to_string()).chain(args).collect());
        let result = self
            .env
            .exec(
                command,
                Some(&ShellExecOptions {
                    on_output: Some(callback),
                    timeout: Some(120.0),
                    inherit_env: Some(true),
                    ..Default::default()
                }),
                signal,
            )
            .await?;
        Ok(result.exit_code)
    }
}

fn operation_error(error: FileError) -> ToolOperationError {
    let code = match error.code {
        FileErrorCode::Aborted => "ABORT_ERR",
        FileErrorCode::NotFound => "ENOENT",
        FileErrorCode::PermissionDenied => "EACCES",
        FileErrorCode::NotDirectory => "ENOTDIR",
        FileErrorCode::IsDirectory => "EISDIR",
        FileErrorCode::Invalid => "EINVAL",
        FileErrorCode::NotSupported => "ENOTSUP",
        FileErrorCode::Unknown => "EIO",
    };
    ToolOperationError::with_code(code, error.message)
}

#[async_trait]
impl ReadOperations for RemoteToolOperations {
    fn remote(&self) -> Option<&RemoteToolOperations> {
        Some(self)
    }

    async fn read_file(&self, path: &Path) -> Result<Vec<u8>, ToolOperationError> {
        self.bounded_read(path, 50 * 1024 * 1024, false).await
    }

    async fn read_text_file(
        &self,
        path: &Path,
        max_bytes: u64,
    ) -> Result<Vec<u8>, ToolOperationError> {
        self.bounded_read(path, max_bytes, false).await
    }

    async fn access(&self, path: &Path) -> Result<(), ToolOperationError> {
        self.stat(path).await.map(|_| ())
    }

    async fn detect_image_mime_type(
        &self,
        path: &Path,
    ) -> Result<Option<String>, ToolOperationError> {
        let bytes = self.bounded_read(path, 4100, true).await?;
        Ok(kiana_core::mime::detect_supported_image_mime_type(&bytes))
    }
}

#[async_trait]
impl WriteOperations for RemoteToolOperations {
    fn remote(&self) -> Option<&RemoteToolOperations> {
        Some(self)
    }

    async fn write_file(&self, path: &Path, content: &str) -> Result<(), ToolOperationError> {
        let path = self.write_target(path).await?;
        self.env
            .write_file(
                &path.to_string_lossy(),
                FileContent::Text(content.to_owned()),
                &BACKGROUND_CONTEXT,
            )
            .await
            .map_err(operation_error)
    }

    async fn mkdir(&self, dir: &Path) -> Result<(), ToolOperationError> {
        self.env
            .create_dir(
                &dir.to_string_lossy(),
                Some(&CreateDirOptions {
                    recursive: Some(true),
                }),
                &BACKGROUND_CONTEXT,
            )
            .await
            .map_err(operation_error)
    }
}

#[async_trait]
impl EditOperations for RemoteToolOperations {
    fn remote(&self) -> Option<&RemoteToolOperations> {
        Some(self)
    }

    async fn read_file(&self, path: &Path) -> Result<Vec<u8>, ToolOperationError> {
        ReadOperations::read_file(self, path).await
    }

    async fn write_file(&self, path: &Path, content: &str) -> Result<(), ToolOperationError> {
        WriteOperations::write_file(self, path, content).await
    }

    async fn access(&self, path: &Path) -> Result<(), ToolOperationError> {
        ReadOperations::access(self, path).await
    }
}

#[async_trait]
impl LsOperations for RemoteToolOperations {
    fn remote(&self) -> Option<&RemoteToolOperations> {
        Some(self)
    }

    async fn exists(&self, path: &Path) -> Result<bool, ToolOperationError> {
        self.env
            .exists(&path.to_string_lossy(), &BACKGROUND_CONTEXT)
            .await
            .map_err(operation_error)
    }

    async fn stat_is_directory(&self, path: &Path) -> Result<bool, ToolOperationError> {
        Ok(self.stat(path).await?.kind == FileKind::Directory)
    }

    async fn readdir(&self, path: &Path) -> Result<Vec<String>, ToolOperationError> {
        let entries = self
            .env
            .list_dir(&path.to_string_lossy(), &BACKGROUND_CONTEXT)
            .await
            .map_err(operation_error)?;
        let mut names = entries
            .into_iter()
            .map(|entry| entry.name)
            .collect::<Vec<_>>();
        names.sort();
        Ok(names)
    }
}

#[async_trait]
impl FindOperations for RemoteToolOperations {
    fn remote(&self) -> Option<&RemoteToolOperations> {
        Some(self)
    }

    async fn exists(&self, path: &Path) -> Result<bool, ToolOperationError> {
        LsOperations::exists(self, path).await
    }

    async fn glob(
        &self,
        pattern: &str,
        cwd: &Path,
        _options: FindGlobOptions,
    ) -> Result<Vec<String>, ToolOperationError> {
        let pattern = if pattern.contains('/') && !pattern.starts_with(['/', '*']) {
            format!("**/{pattern}")
        } else {
            pattern.to_string()
        };
        let mut matcher = ignore::overrides::OverrideBuilder::new(cwd);
        matcher
            .add(&pattern)
            .map_err(|error| ToolOperationError::new(error.to_string()))?;
        let matcher = matcher
            .build()
            .map_err(|error| ToolOperationError::new(error.to_string()))?;
        let listing = self
            .env
            .list_files(
                &cwd.to_string_lossy(),
                Some(&ListFilesOptions {
                    exclude: Some(vec!["node_modules".to_string(), ".git".to_string()]),
                    ..Default::default()
                }),
                &BACKGROUND_CONTEXT,
            )
            .await
            .map_err(operation_error)?;
        Ok(listing
            .entries
            .into_iter()
            .filter_map(|entry| {
                matcher
                    .matched(&entry.path, entry.kind == FileKind::Directory)
                    .is_whitelist()
                    .then_some(entry.path)
            })
            .collect())
    }

    async fn modified(&self, path: &Path) -> Option<SystemTime> {
        let duration = self.stat(path).await.ok()?.mtime_ms / 1000.0;
        let offset = Duration::try_from_secs_f64(duration.abs()).ok()?;
        if duration < 0.0 {
            UNIX_EPOCH.checked_sub(offset)
        } else {
            UNIX_EPOCH.checked_add(offset)
        }
    }
}

#[async_trait]
impl GrepOperations for RemoteToolOperations {
    fn remote(&self) -> Option<&RemoteToolOperations> {
        Some(self)
    }

    async fn is_directory(&self, path: &Path) -> Result<bool, ToolOperationError> {
        LsOperations::stat_is_directory(self, path).await
    }

    async fn read_file(&self, path: &Path) -> Result<String, ToolOperationError> {
        self.env
            .read_text_file(&path.to_string_lossy(), &BACKGROUND_CONTEXT)
            .await
            .map_err(operation_error)
    }
}

struct RemoteBashOperations {
    env: RemoteExecutionEnv,
}

impl BashOperations for RemoteBashOperations {
    fn uses_local_environment(&self) -> bool {
        false
    }

    fn exec<'a>(
        &'a self,
        command: &'a str,
        cwd: &'a str,
        options: BashExecOptions<'a>,
    ) -> BoxFuture<'a, Result<BashExecResult, BoxError>> {
        Box::pin(async move { self.run(command, cwd, options).await })
    }
}

impl RemoteBashOperations {
    async fn run(
        &self,
        command: &str,
        cwd: &str,
        options: BashExecOptions<'_>,
    ) -> Result<BashExecResult, BoxError> {
        let signal = AbortSignal::new();
        // 有界队列：`on_output` 是同步回调不能 await；队列满说明消费端还没跟上，丢掉新的
        // 进度块（流式显示输出，最终结果由 `BashExecResult` 单独返回）。
        let (output, mut chunks) = mpsc::channel::<String>(64);
        let shell_options = ShellExecOptions {
            cwd: (!cwd.is_empty()).then(|| cwd.to_owned()),
            env: options.env,
            inherit_env: Some(true),
            timeout: options.timeout,
            on_output: Some(Arc::new(move |text, _, _| {
                let _ = output.try_send(text.to_owned());
            })),
            ..Default::default()
        };
        // The output callback is owned by the transport, while BashOperations receives
        // a borrowed callback. Relay chunks within this call to retain its lifetime.
        let result = self.env.exec(
            ShellCommand::Shell(command.to_owned()),
            Some(&shell_options),
            &signal,
        );
        tokio::pin!(result);
        let cancelled = wait_for_cancel(options.signal.as_ref());
        tokio::pin!(cancelled);
        let result = loop {
            tokio::select! {
                result = &mut result => break result,
                Some(text) = chunks.recv() => (options.on_data)(text.as_bytes()),
                () = &mut cancelled, if !signal.is_aborted() => signal.abort_without_reason(),
            }
        };
        while let Ok(text) = chunks.try_recv() {
            (options.on_data)(text.as_bytes());
        }
        match result {
            Ok(result) => Ok(BashExecResult {
                exit_code: Some(result.exit_code),
                execution_status: None,
                diagnostics: Vec::new(),
            }),
            Err(error) if error.code == ExecutionErrorCode::Timeout => {
                Err(Box::new(BashOperationError::new("timeout")))
            }
            Err(error) => Err(Box::new(error)),
        }
    }
}

pub(crate) async fn wait_for_cancel(signal: Option<&CancellationToken>) {
    match signal {
        Some(signal) => signal.cancelled().await,
        None => std::future::pending().await,
    }
}
