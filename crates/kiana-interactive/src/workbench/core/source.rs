use async_trait::async_trait;
use futures::stream::LocalBoxStream;
use kiana_session_core::work_protocol::{
    SCHEMA_VERSION, TRANSPORT_VERSION,
    envelope::Request,
    errors::{ErrorCode, ProtocolError},
    foreground::ForegroundSnapshot,
    manifest,
};
use serde::Serialize;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone)]
pub enum SourceUpdate {
    Frame(Value),
    Disconnected,
}

pub type Subscription = LocalBoxStream<'static, Result<SourceUpdate, ProtocolError>>;

#[allow(clippy::double_must_use, reason = "Added by async_trait")]
#[async_trait(?Send)]
pub trait ForegroundSource {
    async fn snapshot(&self) -> Result<ForegroundSnapshot, ProtocolError>;
    async fn read(&self, request: Request) -> Result<Value, ProtocolError>;
    async fn command(&self, request: Request) -> Result<Value, ProtocolError>;
    fn subscribe(&self) -> Subscription;
    fn cancellation_token(&self) -> CancellationToken;

    fn cancel(&self) {
        self.cancellation_token().cancel();
    }
}

pub fn request(
    id: impl Into<String>,
    method: impl Into<String>,
    params: &impl Serialize,
) -> Result<Request, ProtocolError> {
    let Value::Object(params) =
        serde_json::to_value(params).map_err(|_| ProtocolError::new(ErrorCode::InvalidParams))?
    else {
        return Err(ProtocolError::new(ErrorCode::InvalidParams));
    };
    Ok(Request {
        v: TRANSPORT_VERSION,
        id: id.into(),
        method: method.into(),
        params,
    })
}

pub(crate) fn validate_method(request: &Request, write: bool) -> Result<(), ProtocolError> {
    if request.v != TRANSPORT_VERSION {
        return Err(ProtocolError::new(ErrorCode::UnsupportedSchema));
    }
    let method = &manifest()["methods"][&request.method];
    if method["since"] != SCHEMA_VERSION {
        return Err(ProtocolError::new(ErrorCode::MethodNotFound));
    }
    let valid_access = if write {
        matches!(method["access"].as_str(), Some("control" | "administer"))
    } else {
        method["access"] == "read"
    };
    if !valid_access {
        return Err(ProtocolError::new(ErrorCode::CapabilityDenied));
    }
    request
        .decode_params::<serde_json::Map<String, Value>>()
        .map_err(ProtocolError::new)?;
    Ok(())
}
