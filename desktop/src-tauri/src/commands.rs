//! Desktop IPC command registry, parameter decoding, and backend dispatch.

use std::path::PathBuf;

use kiana_session_core::work_protocol::errors::{ErrorCode, ProtocolError};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::security::UpdateVerifier;

macro_rules! registry {
    ($( $variant:ident($args:ty) => $invoke:ident; )+) => {
        /// A registered desktop IPC operation name.
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        pub enum CommandName { $( $variant, )+ }

        impl CommandName {
            /// Every operation registered with the desktop shell.
            pub const ALL: &[Self] = &[$(Self::$variant,)+];

            /// Returns the command name sent by the webview.
            pub const fn invoke(self) -> &'static str {
                match self { $(Self::$variant => stringify!($invoke),)+ }
            }

            /// Decodes a webview JSON payload as this command’s typed arguments.
            pub fn decode(self, args: Value) -> Result<ShellCommand, ErrorCode> {
                self.decode_ref(&args)
            }

            fn decode_ref(self, args: &Value) -> Result<ShellCommand, ErrorCode> {
                match self {
                    $(Self::$variant => decode_args(args).map(ShellCommand::$variant),)+
                }
            }
        }

        /// A decoded desktop IPC operation ready to dispatch.
        #[derive(Debug)]
        pub enum ShellCommand { $( $variant($args), )+ }

        #[cfg(feature = "tauri-runtime")]
        pub mod runtime {
            //! Tauri window validation and native IPC command registration.

            use super::*;
            use crate::security::validate_window;

            struct State {
                backend: std::sync::Arc<dyn Backend + Send + Sync>,
            }

            $(
                #[tauri::command]
                async fn $invoke(
                    window: tauri::WebviewWindow,
                    state: tauri::State<'_, State>,
                    request: tauri::ipc::Request<'_>,
                ) -> Result<Value, ProtocolError> {
                    validate_window(window.label()).map_err(ProtocolError::new)?;
                    let tauri::ipc::InvokeBody::Json(params) = request.body() else {
                        return Err(ProtocolError::new(ErrorCode::InvalidParams));
                    };
                    let call = CommandName::$variant
                        .decode_ref(params)
                        .map_err(ProtocolError::new)?;
                    let backend = state.backend.clone();
                    tauri::async_runtime::spawn_blocking(move || call.dispatch(backend.as_ref()))
                        .await.map_err(|_| ProtocolError::new(ErrorCode::Invalid))?
                }
            )+

            /// Runs the Tauri shell and shuts down the backend when it exits.
            pub fn run(backend: Box<dyn Backend + Send + Sync>) -> tauri::Result<()> {
                use tauri::{Manager, RunEvent};

                tauri::Builder::default()
                    .manage(State {
                        backend: backend.into(),
                    })
                    .invoke_handler(tauri::generate_handler![$($invoke),+])
                    .build(tauri::generate_context!())?
                    .run(|app_handle, event| {
                        if matches!(event, RunEvent::Exit) {
                            app_handle.state::<State>().backend.shutdown();
                        }
                    });
                Ok(())
            }
        }
    };
}

registry! {
    HostStatus(StatusParams) => host_status;
    HostRestart(NoParams) => host_restart;
    LogsTail(LogsTail) => logs_tail;
    GetSyncStatus(NoParams) => get_sync_status;
    VerifyUpdatePackage(NoParams) => verify_update_package;
    GetDaemonEndpoint(NoParams) => get_daemon_endpoint;
    PickFolder(NoParams) => pick_folder;
    SaveDiagnosticsBundle(DiagnosticsBundle) => save_diagnostics_bundle;
}

/// Arguments for requesting the most recent host log lines.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogsTail {
    pub limit: u32,
}

/// Bytes of the locally exported ZIP, without a client-selected destination.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiagnosticsBundle {
    archive: Vec<u8>,
}

/// Empty object required for a command without arguments.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NoParams {}

/// Optional refresh argument accepted by the host status command.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusParams {
    #[serde(default, rename = "refresh")]
    _refresh: bool,
}

fn decode_args<T: DeserializeOwned>(args: &Value) -> Result<T, ErrorCode> {
    if !args.is_object() {
        return Err(ErrorCode::InvalidParams);
    }
    T::deserialize(args).map_err(|_| ErrorCode::InvalidParams)
}

impl ShellCommand {
    /// Runs the decoded operation through the shell or its backend.
    pub fn dispatch(&self, backend: &dyn Backend) -> Result<Value, ProtocolError> {
        match self {
            Self::HostStatus(_) => backend.host_status(),
            Self::HostRestart(_) => backend.host_restart(),
            Self::LogsTail(args) => backend.logs_tail(args.limit),
            Self::GetSyncStatus(_) => backend.get_sync_status(),
            Self::GetDaemonEndpoint(_) => backend.get_daemon_endpoint(),
            Self::PickFolder(_) => crate::folder_picker::pick_folder().map(|path| json!(path)),
            Self::SaveDiagnosticsBundle(args) => {
                crate::diagnostics::save(&args.archive).map(|path| json!(path.to_string_lossy()))
            }
            Self::VerifyUpdatePackage(_) => {
                let Some(path) = backend.pick_update_file()? else {
                    return Ok(Value::Null);
                };
                let verified = backend.update_verifier()?.verify_file(&path)?;
                Ok(verified.into_value())
            }
        }
    }
}

/// Host lifecycle, diagnostics, and update services exposed to desktop commands.
pub trait Backend {
    fn shutdown(&self) {}

    fn host_status(&self) -> Result<Value, ProtocolError> {
        Ok(json!({"state": "disconnected"}))
    }

    fn host_restart(&self) -> Result<Value, ProtocolError> {
        Err(ProtocolError::new(ErrorCode::NotInitialized))
    }

    fn get_sync_status(&self) -> Result<Value, ProtocolError> {
        Err(ProtocolError::new(ErrorCode::NotInitialized))
    }

    fn get_daemon_endpoint(&self) -> Result<Value, ProtocolError> {
        Err(ProtocolError::new(ErrorCode::NotInitialized))
    }

    fn update_verifier(&self) -> Result<&UpdateVerifier, ProtocolError> {
        UpdateVerifier::application()
    }

    fn pick_update_file(&self) -> Result<Option<PathBuf>, ProtocolError> {
        crate::folder_picker::pick_update_file()
    }

    fn logs_tail(&self, _limit: u32) -> Result<Value, ProtocolError> {
        Err(ProtocolError::new(ErrorCode::NotInitialized))
    }
}
