//! Manual OAuth callback URL parsing and dual-track completion for SSH / headless environments.

use std::future::Future;
use std::net::IpAddr;
use std::sync::Arc;

use tokio::sync::oneshot;
use url::Url;

use super::{OAuthCallback, OAuthCallbackServer, OAuthFailure};

/// Parse and validate a manually pasted OAuth redirect URL (for SSH / DevContainer / headless
/// workflows where the browser runs on another machine).
///
/// Security properties:
/// - Never echoes the raw pasted URL, `code`, or `state` in error messages.
/// - Rejects embedded URL credentials (`user:pass@...`), fragments, and control characters.
/// - Verifies scheme, port, path, and host match `expected_redirect_uri` (allowing loopback host
///   equivalence such as `localhost` ↔ `127.0.0.1` / `[::1]`), and requires any fixed query parameters.
/// - Verifies `state` matches `expected_state` using constant-time byte comparison.
/// - Returns the callback's `iss` for the OAuth flow to validate against the discovered issuer.
pub fn parse_pasted_callback_url(
    input: &str,
    expected_redirect_uri: &str,
    expected_state: &str,
) -> Result<OAuthCallback, OAuthFailure> {
    if expected_state.is_empty() {
        return Err(OAuthFailure::error(
            "Expected OAuth state must not be empty",
        ));
    }
    let expected = Url::parse(expected_redirect_uri.trim())
        .map_err(|_| OAuthFailure::error("Configured OAuth redirect URI is invalid"))?;
    let candidate = strip_wrapping_delimiters(input.trim());
    if candidate.is_empty() || candidate.chars().any(char::is_control) {
        return Err(OAuthFailure::error(
            "Invalid pasted OAuth callback URL. Paste the full redirect URL from your browser address bar.",
        ));
    }
    let pasted = Url::parse(candidate).map_err(|_| {
        OAuthFailure::error(
            "Invalid pasted OAuth callback URL. Paste the complete http:// or https:// redirect URL from your browser.",
        )
    })?;
    if !matches!(pasted.scheme(), "http" | "https") {
        return Err(OAuthFailure::error(
            "Pasted OAuth callback URL must use http or https.",
        ));
    }
    if !pasted.username().is_empty() || pasted.password().is_some() || pasted.fragment().is_some() {
        return Err(OAuthFailure::error(
            "Pasted OAuth callback URL must not include credentials or a fragment.",
        ));
    }
    if pasted.scheme() != expected.scheme()
        || pasted.port_or_known_default() != expected.port_or_known_default()
        || pasted.path() != expected.path()
        || !hosts_compatible(&expected, &pasted)
        || !has_fixed_query(&expected, &pasted)
    {
        return Err(OAuthFailure::error(
            "The pasted URL does not match the expected OAuth redirect URI.",
        ));
    }
    let Some(state) = response_parameter(&pasted, "state")? else {
        return Err(OAuthFailure::error(
            "The pasted OAuth callback URL is missing the required state parameter.",
        ));
    };
    if !constant_time_eq(state.as_bytes(), expected_state.as_bytes()) {
        return Err(OAuthFailure::error(
            "The pasted OAuth callback URL has a mismatched state parameter. Start sign-in again if the link expired.",
        ));
    }
    let code = response_parameter(&pasted, "code")?;
    if let Some(error) = response_parameter(&pasted, "error")? {
        // The provider can echo callback URLs or credentials in its untrusted error fields.
        return Err(OAuthFailure::error(
            match (error.as_str(), code.is_some()) {
                (_, true) => {
                    "The pasted OAuth callback includes both an error and an authorization code."
                }
                ("access_denied", false) => "User cancelled",
                _ => "The OAuth provider rejected sign-in.",
            },
        ));
    }
    let Some(code) = code else {
        return Err(OAuthFailure::error(
            "The pasted OAuth callback URL did not include an authorization code.",
        ));
    };
    let iss = response_parameter(&pasted, "iss")?;
    Ok(OAuthCallback { code, state, iss })
}

fn strip_wrapping_delimiters(text: &str) -> &str {
    for (open, close) in [('<', '>'), ('"', '"'), ('\'', '\'')] {
        if let Some(inner) = text
            .strip_prefix(open)
            .and_then(|rest| rest.strip_suffix(close))
        {
            return inner.trim();
        }
    }
    text
}

fn hosts_compatible(expected: &Url, pasted: &Url) -> bool {
    let (Some(expected_host), Some(pasted_host)) = (expected.host_str(), pasted.host_str()) else {
        return false;
    };
    if expected_host.eq_ignore_ascii_case(pasted_host) {
        return true;
    }
    is_loopback_host(expected_host) && is_loopback_host(pasted_host)
}

fn is_loopback_host(host: &str) -> bool {
    let host = host
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(host);
    if host.eq_ignore_ascii_case("localhost") || host.eq_ignore_ascii_case("localhost.") {
        return true;
    }
    host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    let mut diff = left.len() ^ right.len();
    for (&a, &b) in left.iter().zip(right.iter()) {
        diff |= usize::from(a ^ b);
    }
    diff == 0
}

fn has_fixed_query(expected: &Url, pasted: &Url) -> bool {
    let mut fixed = expected.query_pairs().collect::<Vec<_>>();
    for pair in pasted.query_pairs() {
        if let Some(position) = fixed.iter().position(|item| *item == pair) {
            fixed.swap_remove(position);
        }
    }
    fixed.is_empty()
}

fn response_parameter(url: &Url, name: &str) -> Result<Option<String>, OAuthFailure> {
    let mut matching = url.query_pairs().filter(|(key, _)| key == name);
    let first = matching.next();
    if matching.next().is_some() {
        return Err(OAuthFailure::error(format!(
            "The pasted OAuth callback contains more than one {name} parameter."
        )));
    }
    Ok(first
        .map(|(_, value)| value.into_owned())
        .filter(|value| !value.is_empty()))
}

impl OAuthCallbackServer {
    /// Validate and complete a pending OAuth sign-in from a manually pasted redirect URL (for
    /// SSH / headless terminals).
    ///
    /// Invalid pasted URLs return `Err` without cancelling the pending loopback listener so the
    /// user can retry pasting or still complete sign-in via the browser.
    pub fn submit_pasted_callback_url(
        &self,
        expected_state: &str,
        pasted_url: &str,
    ) -> Result<OAuthCallback, OAuthFailure> {
        let (expected_redirect, timer) = {
            let pending = self.inner.lock_pending();
            let entry = pending
                .get(expected_state)
                .ok_or_else(|| OAuthFailure::error("Invalid or expired OAuth state"))?;
            (
                self.expected_redirect_for(entry.path.as_deref()),
                Arc::clone(&entry.timer),
            )
        };
        let parsed = parse_pasted_callback_url(pasted_url, &expected_redirect, expected_state)?;
        let Some(entry) = self.inner.take_pending_attempt(expected_state, &timer) else {
            return Err(OAuthFailure::error("Invalid or expired OAuth state"));
        };
        entry.timer.cancel();
        let _ = entry.sender.send(Ok(parsed.clone()));
        Ok(parsed)
    }

    /// Wait for either a loopback browser callback or a manually pasted callback URL delivered on
    /// `pasted_url` (whichever completes first). If the manual input channel closes without a
    /// URL, continue waiting for the loopback callback.
    pub fn wait_for_callback_or_pasted(
        &self,
        state: impl Into<String>,
        path: Option<String>,
        pasted_url: oneshot::Receiver<String>,
    ) -> Result<impl Future<Output = Result<OAuthCallback, OAuthFailure>>, OAuthFailure> {
        let state = state.into();
        let expected_redirect = self.expected_redirect_for(path.as_deref());
        let (timer, wait_http) = self.register_callback(state.clone(), path)?;
        let inner = Arc::clone(&self.inner);
        Ok(async move {
            tokio::pin!(wait_http);
            tokio::select! {
                biased;
                result = &mut wait_http => result,
                pasted = pasted_url => {
                    let Ok(raw) = pasted else {
                        return wait_http.await;
                    };
                    let parsed = parse_pasted_callback_url(&raw, &expected_redirect, &state);
                    let Some(entry) = inner.take_pending_attempt(&state, &timer) else {
                        // The HTTP callback, timer, or server shutdown has already won.
                        return wait_http.await;
                    };
                    entry.timer.cancel();
                    parsed
                }
            }
        })
    }

    fn expected_redirect_for(&self, path: Option<&str>) -> String {
        match path {
            Some(path) => {
                let mut url = self.inner.base.clone();
                url.set_path(path);
                url.set_query(None);
                url.set_fragment(None);
                url.to_string()
            }
            None => self.inner.redirect_url.clone(),
        }
    }
}
