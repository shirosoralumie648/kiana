//! Extracts control-plane credentials from HTTP cookies.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use hyper::Request;
use hyper::body::Incoming;
use kiana_session_core::work_protocol::{
    errors::ErrorCode,
    hello::{Capability, ClientIdentity, ClientPurpose},
};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::daemon::constant_time_eq;
use crate::daemon::security::{RateWindow, one_header};
use crate::v3_control::Connection;

use super::{ControlPlane, PairedClient, TOKEN_TTL_MS, cookie_name};

// Each window negotiates its own event stream and lease. The header only
// partitions an already authenticated, non-expiring local Host credential.
// The parent continues to own the rate limits and cancellation.
impl PairedClient {
    fn window(&mut self, nonce: &str) -> Result<Arc<Connection>, ErrorCode> {
        const MAX_WINDOWS: usize = 32;
        if nonce.len() != 32 || !nonce.bytes().all(|v| v.is_ascii_hexdigit()) {
            return Err(ErrorCode::TokenInvalid);
        }
        if let Some((connection, used)) = self.windows.get_mut(nonce) {
            if connection.cancellation().is_cancelled() {
                return Err(ErrorCode::TokenInvalid);
            }
            *used = Instant::now();
            return Ok(Arc::clone(connection));
        }
        if self.windows.len() >= MAX_WINDOWS {
            let stale = self
                .windows
                .iter()
                .filter(|(_, (connection, _))| Arc::strong_count(connection) == 1)
                .min_by_key(|(_, (_, used))| *used)
                .map(|(nonce, _)| nonce.clone())
                .ok_or(ErrorCode::RateLimited)?;
            if let Some((old, _)) = self.windows.remove(&stale) {
                old.cancellation().cancel();
            }
        }
        let connection = Arc::new(self.connection.local_window());
        self.windows
            .insert(nonce.to_owned(), (Arc::clone(&connection), Instant::now()));
        Ok(connection)
    }
}

impl ControlPlane {
    pub(in crate::daemon) fn register_local_client(&self, purpose: ClientPurpose) -> String {
        let token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        self.register_bearer(
            purpose,
            token.clone(),
            Some(self.clock.now_ms().saturating_add(TOKEN_TTL_MS)),
        );
        token
    }

    pub(in crate::daemon) fn register_bearer(
        &self,
        purpose: ClientPurpose,
        token: String,
        expires_at_ms: Option<u64>,
    ) {
        let client_id = uuid::Uuid::new_v4().simple().to_string();
        let connection = Arc::new(Connection::new(
            ClientIdentity {
                client_id: client_id.clone(),
                principal_id: "local".into(),
                tenant_id: None,
                purpose,
                expires_at_ms,
            },
            vec![Capability::Read, Capability::Control],
            false,
            CancellationToken::new(),
        ));
        crate::lock_unpoisoned(&self.state).clients.insert(
            client_id,
            PairedClient {
                cookie: uuid::Uuid::new_v4().simple().to_string(),
                bearer: Some(token),
                connection,
                windows: HashMap::new(),
                hello_attempts: VecDeque::new(),
                request_budget: RateWindow::default(),
            },
        );
    }

    pub(in crate::daemon) fn authenticate(
        &self,
        request: &Request<Incoming>,
        port: u16,
        client_rate: u32,
    ) -> Result<Arc<Connection>, ErrorCode> {
        let mut state = crate::lock_unpoisoned(&self.state);
        let authorized = if request.headers().contains_key(hyper::header::AUTHORIZATION) {
            one_header(request, "authorization")
                .and_then(|header| {
                    let (scheme, token) = header.split_once(' ')?;
                    scheme.eq_ignore_ascii_case("bearer").then_some(token)
                })
                .and_then(|token| {
                    state.clients.values_mut().find(|client| {
                        client
                            .bearer
                            .as_deref()
                            .is_some_and(|expected| constant_time_eq(token, expected))
                    })
                })
        } else {
            one_header(request, "x-kiana-client")
                .and_then(|id| state.clients.get_mut(id))
                .filter(|client| {
                    client.bearer.is_none()
                        && request_cookie(request, port)
                            .is_some_and(|cookie| constant_time_eq(cookie, &client.cookie))
                })
        };
        let Some(client) = authorized.filter(|client| {
            !client.connection.cancellation().is_cancelled()
                && client
                    .connection
                    .expires_at_ms()
                    .is_none_or(|expires| self.clock.now_ms() < expires)
        }) else {
            return Err(ErrorCode::TokenInvalid);
        };
        if !client.request_budget.take(client_rate, Instant::now()) {
            return Err(ErrorCode::RateLimited);
        }
        if self.local_http.is_some()
            && client.bearer.is_some()
            && client.connection.expires_at_ms().is_none()
            && request.headers().contains_key("x-kiana-client")
        {
            return client
                .window(one_header(request, "x-kiana-client").ok_or(ErrorCode::TokenInvalid)?);
        }
        Ok(Arc::clone(&client.connection))
    }
}

fn request_cookie(request: &Request<Incoming>, port: u16) -> Option<&str> {
    let name = cookie_name(port);
    let mut cookies = one_header(request, "cookie")?
        .split(';')
        .filter_map(|cookie| {
            let (key, value) = cookie.trim().split_once('=')?;
            (key == name).then_some(value)
        });
    let cookie = cookies.next()?;
    cookies.next().is_none().then_some(cookie)
}
