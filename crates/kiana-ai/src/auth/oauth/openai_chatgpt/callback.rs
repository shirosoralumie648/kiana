//! One private listener for one authorization. Browser and paste input
//! share a parser. Only a callback carrying this attempt's state can end it.
use super::{AuthError, DYNAMIC_CLIENT_ID, identity::ISSUER};
use crate::utils::oauth_page::{oauth_error_html, oauth_success_html};
use std::{collections::HashMap, sync::Arc, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;
use url::Url;

pub(super) struct Grant {
    pub code: String,
    pub client_id: String,
}

pub(super) fn issued(id: &str) -> bool {
    !id.is_empty()
        && id != DYNAMIC_CLIENT_ID
        && id.len() <= 256
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

pub(super) struct Attempt {
    pub redirect: String,
    pub state: String,
    pub returning: Option<String>,
}

impl Attempt {
    pub async fn start(
        state: String,
        returning: Option<String>,
    ) -> Result<(Arc<Self>, TcpListener), AuthError> {
        let failed = |_| AuthError::new("Cannot start a local ChatGPT sign-in callback");
        let listener = TcpListener::bind(std::net::SocketAddr::from(([127, 0, 0, 1], 0)))
            .await
            .map_err(failed)?;
        let address = listener.local_addr().map_err(failed)?;
        let redirect = format!("http://{address}/auth/callback");
        Ok((
            Arc::new(Self {
                redirect,
                state,
                returning,
            }),
            listener,
        ))
    }

    fn fields(&self, raw: &str) -> Option<HashMap<String, String>> {
        if raw.len() > 16 * 1024 || raw.contains('#') || raw.chars().any(char::is_control) {
            return None;
        }
        let (base, _) = raw.split_once('?')?;
        if base != self.redirect {
            return None;
        }
        let url = Url::parse(raw).ok()?;
        let mut params = HashMap::new();
        for (key, value) in url.query_pairs() {
            if value.chars().any(char::is_control)
                || params
                    .insert(key.into_owned(), value.into_owned())
                    .is_some()
            {
                return None;
            }
        }
        if params.get("state")? != &self.state || params.get("iss").is_some_and(|s| s != ISSUER) {
            return None;
        }
        Some(params)
    }

    fn finish(&self, mut params: HashMap<String, String>) -> Result<Grant, AuthError> {
        if params.contains_key("error") {
            return Err(AuthError::new("ChatGPT authorization was not granted"));
        }
        let code = params
            .remove("code")
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| AuthError::new("Missing authorization code"))?;
        let client_id = match (&self.returning, params.remove("client_id")) {
            (Some(id), None) => id.clone(),
            (Some(id), Some(returned)) if returned == *id => returned,
            (None, Some(id)) if issued(&id) => id,
            _ => {
                return Err(AuthError::new(
                    "Missing or mismatched issued ChatGPT client ID",
                ));
            }
        };
        Ok(Grant { code, client_id })
    }

    pub fn pasted(&self, input: &str) -> Result<Grant, AuthError> {
        let fields = self.fields(input.trim()).ok_or_else(|| {
            AuthError::new("Paste the full callback URL for this ChatGPT sign-in")
        })?;
        self.finish(fields)
    }

    async fn socket(&self, mut stream: TcpStream) -> Option<Result<Grant, AuthError>> {
        let mut raw = Vec::new();
        let mut chunk = [0; 2048];
        while !raw.windows(4).any(|w| w == b"\r\n\r\n") {
            let n = stream.read(&mut chunk).await.ok()?;
            if n == 0 || raw.len() + n > 16 * 1024 {
                return None;
            }
            raw.extend_from_slice(&chunk[..n]);
        }
        let request = std::str::from_utf8(&raw).ok()?;
        let path = request
            .lines()
            .next()?
            .strip_prefix("GET ")?
            .split_once(' ')?
            .0;
        let result = path
            .strip_prefix("/auth/callback?")
            .and_then(|query| self.fields(&format!("{}?{query}", self.redirect)))
            .map(|fields| self.finish(fields));
        let (status, html) = if matches!(result, Some(Ok(_))) {
            (
                "200 OK",
                oauth_success_html("Return to Kiana to finish signing in."),
            )
        } else {
            (
                "400 Bad Request",
                oauth_error_html("Invalid or declined sign-in. Return to Kiana.", None),
            )
        };
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{html}",
            html.len()
        );
        let _ = stream.write_all(response.as_bytes()).await;
        result
    }

    pub async fn wait(self: Arc<Self>, listener: TcpListener) -> Result<Grant, AuthError> {
        // Dropping the JoinSet cancels preconnected browser sockets too.
        let mut connections = JoinSet::new();
        loop {
            tokio::select! {
                accepted = listener.accept(), if connections.len() < 16 => {
                    let (stream, _) = accepted.map_err(|_|AuthError::new("ChatGPT callback failed"))?;
                    let attempt = self.clone();
                    connections.spawn(async move {
                        tokio::time::timeout(Duration::from_secs(5), attempt.socket(stream)).await.ok().flatten()
                    });
                }
                result = connections.join_next(), if !connections.is_empty() => {
                    if let Some(Ok(Some(grant))) = result { return grant; }
                }
            }
        }
    }
}
