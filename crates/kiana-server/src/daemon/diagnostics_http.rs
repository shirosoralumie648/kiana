//! Previews or downloads the same redacted support bundle as the CLI doctor.

use std::path::PathBuf;

use hyper::header::{CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE, HeaderValue};
use hyper::{Method, Response, StatusCode};
use kiana_session::doctor::Bundle;
use tokio_util::sync::CancellationToken;

use crate::daemon::{ServerBody, full_body, json_response, text_response};

pub(super) struct Diagnostics {
    agent_dir: PathBuf,
    cwd: PathBuf,
    bearer: String,
}

#[derive(Clone, Copy)]
pub(super) enum Endpoint {
    Preview,
    Export,
}

impl Endpoint {
    pub(super) fn at(path: &str) -> Option<Self> {
        match path {
            "/api/v1/diagnostics/bundle/preview" => Some(Self::Preview),
            "/api/v1/diagnostics/bundle/export" => Some(Self::Export),
            _ => None,
        }
    }

    pub(super) fn methods(self) -> &'static [&'static str] {
        match self {
            Self::Preview => &["GET"],
            Self::Export => &["POST"],
        }
    }
}

impl Diagnostics {
    pub(super) fn new(agent_dir: PathBuf, cwd: PathBuf, bearer: String) -> Self {
        Self {
            agent_dir,
            cwd,
            bearer,
        }
    }

    pub(super) async fn route(
        &self,
        endpoint: Endpoint,
        method: &Method,
        cancel: &CancellationToken,
    ) -> Response<ServerBody> {
        if !endpoint.methods().contains(&method.as_str()) {
            return text_response(StatusCode::METHOD_NOT_ALLOWED, "method not allowed");
        }
        let secrets = [self.bearer.as_str()];
        let bundle = tokio::select! {
            biased;
            () = cancel.cancelled() => return text_response(StatusCode::REQUEST_TIMEOUT, "request canceled"),
            bundle = Bundle::collect_with_secrets(&self.agent_dir, &self.cwd, &secrets) => bundle,
        };
        let mut response = match endpoint {
            Endpoint::Preview => json_response(&bundle.preview()),
            Endpoint::Export => match tokio::task::spawn_blocking(move || bundle.zip_bytes()).await
            {
                Ok(Ok(archive)) => zip_response(archive),
                _ => text_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "could not create the redacted diagnostic bundle",
                ),
            },
        };
        response
            .headers_mut()
            .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
        response
    }
}

fn zip_response(archive: Vec<u8>) -> Response<ServerBody> {
    Response::builder()
        .header(CONTENT_TYPE, "application/zip")
        .header(
            CONTENT_DISPOSITION,
            "attachment; filename=kiana-diagnostics.zip",
        )
        .body(full_body(archive))
        .expect("fixed ZIP response headers")
}
