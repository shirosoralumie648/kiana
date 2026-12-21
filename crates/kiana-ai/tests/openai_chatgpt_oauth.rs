//! Offline end-to-end OAuth tests. Only the callback uses the network
//! (an ephemeral loopback socket). The mock issuer creates its own key.
#![cfg(not(target_arch = "wasm32"))]

use aws_lc_rs::{
    rand::SystemRandom,
    rsa::{KeyPair, KeySize},
    signature::{KeyPair as _, RSA_PKCS1_SHA256},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use kiana_ai::auth::oauth::openai_chatgpt::OpenAIChatGPTOAuth;
use kiana_ai::auth::oauth::testing::{
    MockFetch, MockInteraction, PromptFuture, VirtualClock, responding_prompt,
};
use kiana_ai::auth::oauth::{OAuthFetchResponse, form_urldecode};
use kiana_ai::auth::types::{AuthEvent, AuthPrompt, LoginOptions, OAuthAuth, OAuthCredential};
use kiana_ai::utils::abort::AbortScope;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use url::Url;

const CLIENT: &str = "oaiapp_kiana_fixture";
const ISSUER: &str = "https://auth.openai.com";
const SCOPE: &str = "openid offline_access resource.invoke chatgpt.tokens.use.direct";
const HOST: &str = "e61bbe28-07ef-466d-8e5d-a344f94ab305";
const NOW: u64 = 1_800_000_000;

static SIGNER: LazyLock<KeyPair> = LazyLock::new(|| KeyPair::generate(KeySize::Rsa2048).unwrap());

type Query = HashMap<String, String>;
fn encode(value: Value) -> String {
    B64.encode(serde_json::to_vec(&value).unwrap())
}
fn signed(nonce: &str, case: &str) -> String {
    let mut claims = json!({"iss":ISSUER,"aud":CLIENT,"sub":"person","email":"user@example.com","exp":NOW+3600,"iat":NOW,"nonce":nonce});
    match case {
        "expired" => claims["exp"] = json!(NOW - 1),
        "wrong-nonce" => claims["nonce"] = json!("wrong"),
        "other-subject" => claims["sub"] = json!("someone-else"),
        "wrong-audience" => claims["aud"] = json!("wrong"),
        "wrong-issuer" => claims["iss"] = json!("https://issuer.example"),
        "missing-azp" => claims["aud"] = json!([CLIENT, "second"]),
        _ => {}
    }
    let kid = if case == "unknown-key" {
        "other"
    } else {
        "fixture"
    };
    let input = format!(
        "{}.{}",
        encode(json!({"alg":"RS256","kid":kid})),
        encode(claims)
    );
    let mut signature = vec![0; SIGNER.public_modulus_len()];
    SIGNER
        .sign(
            &RSA_PKCS1_SHA256,
            &SystemRandom::new(),
            input.as_bytes(),
            &mut signature,
        )
        .unwrap();
    if case == "bad-signature" {
        signature[0] ^= 1;
    }
    format!("{input}.{}", B64.encode(signature))
}

fn authorization(events: &[AuthEvent]) -> Query {
    let url = events
        .iter()
        .rev()
        .find_map(|e| match e {
            AuthEvent::AuthUrl { url, .. } => Some(Url::parse(url).unwrap()),
            _ => None,
        })
        .expect("authorize URL");
    assert_eq!(url.origin().ascii_serialization(), ISSUER);
    assert_eq!(url.path(), "/api/accounts/authorize");
    let q: Query = url.query_pairs().into_owned().collect();
    assert_eq!(q["code_challenge_method"], "S256");
    assert!(
        q["scope"]
            .split_whitespace()
            .any(|s| s == "chatgpt.tokens.use.direct")
    );
    assert!(!q.contains_key("id_token_hint"));
    assert!(!q["state"].is_empty() && q["state"] != q["nonce"]);
    q
}

fn browser(callback: Url) -> PromptFuture {
    Box::pin(async move {
        let addr = callback.socket_addrs(|| None).unwrap()[0];
        assert!(addr.ip().is_loopback());
        // Idle preconnections and stray requests must not steal the callback.
        let _idle = tokio::net::TcpStream::connect(addr).await.unwrap();
        let mut stray = tokio::net::TcpStream::connect(addr).await.unwrap();
        stray
            .write_all(b"GET /auth/callback?state=other HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .await
            .unwrap();
        let mut response = String::new();
        stray.read_to_string(&mut response).await.unwrap();
        assert!(response.starts_with("HTTP/1.1 400"));
        let mut conn = tokio::net::TcpStream::connect(addr).await.unwrap();
        let request = format!(
            "GET {}?{} HTTP/1.1\r\nHost: {addr}\r\n\r\n",
            callback.path(),
            callback.query().unwrap()
        );
        conn.write_all(request.as_bytes()).await.unwrap();
        std::future::pending().await
    })
}

fn fixture(case: &'static str) -> (Arc<MockInteraction>, OpenAIChatGPTOAuth, Arc<MockFetch>) {
    let ui = MockInteraction::new(AbortScope::new());
    let events = ui.events_handle();
    ui.set_handler(move |request| {
        if let AuthPrompt::Select { options, .. } = request.prompt {
            assert!(options[0].label.contains("user@example.com"));
            assert_eq!(options.last().unwrap().id, "new");
            return responding_prompt("1");
        }
        assert_eq!(request.prompt.type_name(), "manual_code");
        let q = authorization(&events.lock().unwrap());
        let mut cb = Url::parse(&q["redirect_uri"]).unwrap();
        assert_eq!(cb.host_str(), Some("127.0.0.1"));
        let state = if case == "wrong-state" {
            "wrong"
        } else {
            &q["state"]
        };
        cb.query_pairs_mut()
            .append_pair(
                "code",
                if q["client_id"] == "dynamic_agent_client" {
                    "one-use"
                } else {
                    "fresh-code"
                },
            )
            .append_pair("state", state);
        if q["client_id"] == "dynamic_agent_client" {
            assert_eq!(
                q["agent_name_hint"],
                if case == "custom-name" {
                    "Kiana Desktop"
                } else {
                    "Kiana"
                }
            );
            if case != "missing-client" {
                cb.query_pairs_mut().append_pair(
                    "client_id",
                    if case == "dynamic" {
                        "dynamic_agent_client"
                    } else {
                        CLIENT
                    },
                );
            }
        } else {
            assert_eq!(q["client_id"], CLIENT);
            assert!(!q.contains_key("agent_name_hint"));
        }
        match case {
            "wrong-origin" => {
                cb.set_host(Some("other.example")).unwrap();
            }
            "duplicate" => {
                cb.query_pairs_mut().append_pair("client_id", CLIENT);
            }
            "browser" => return browser(cb),
            _ => {}
        }
        responding_prompt(cb.to_string())
    });
    let events = ui.events_handle();
    let fetch = MockFetch::new(move |r| {
        let q = authorization(&events.lock().unwrap());
        let form: Query = form_urldecode(&r.body_text()).into_iter().collect();
        let value = match r.url.as_str() {
            "https://auth.openai.com/.well-known/jwks.json" => {
                let public = SIGNER.public_key();
                json!({"keys":[{"kid":"fixture","use":"sig","kty":"RSA","alg":"RS256","n":B64.encode(public.modulus().big_endian_without_leading_zero()),"e":B64.encode(public.exponent().big_endian_without_leading_zero())}]})
            }
            "https://auth.openai.com/api/accounts/oauth/token" => {
                assert_eq!(form["client_id"], CLIENT);
                assert_eq!(form["resource"], "https://api.openai.com/v1");
                match form["grant_type"].as_str() {
                    "authorization_code" => {
                        let registering = q["client_id"] == "dynamic_agent_client";
                        assert_eq!(
                            form["code"],
                            if registering { "one-use" } else { "fresh-code" }
                        );
                        assert_eq!(form["redirect_uri"], q["redirect_uri"]);
                        assert_eq!(
                            B64.encode(Sha256::digest(form["code_verifier"].as_bytes())),
                            q["code_challenge"]
                        );
                        if case == "always-expired" || (case == "expired-code" && registering) {
                            return Box::pin(async {
                                Ok(OAuthFetchResponse::json_response(
                                    400,
                                    &json!({"error":"invalid_grant"}),
                                ))
                            });
                        }
                        let scope = if case == "missing-direct" {
                            "openid"
                        } else {
                            SCOPE
                        };
                        json!({"access_token":"access-fixture","refresh_token":"refresh-fixture","expires_in":3600,"scope":scope,"id_token":signed(&q["nonce"],case)})
                    }
                    "refresh_token" => {
                        assert_eq!(form["refresh_token"], "refresh-fixture");
                        let mut response = json!({"access_token":"access-next","refresh_token":"refresh-next","expires_in":1800});
                        if case == "missing-refresh" {
                            response.as_object_mut().unwrap().remove("refresh_token");
                        }
                        if case == "changed-on-refresh" {
                            response["id_token"] = json!(signed("", "other-subject"));
                        }
                        if case == "dropped-scope" {
                            response["scope"] = json!("openid");
                        }
                        response
                    }
                    _ => panic!("unexpected grant type"),
                }
            }
            "https://auth.openai.com/api/accounts/oauth/revoke" => {
                assert_eq!(form["token_type_hint"], "refresh_token");
                assert_eq!(form["client_id"], CLIENT);
                assert_eq!(form["token"], "refresh-next");
                json!({})
            }
            _ => panic!("unexpected request"),
        };
        Box::pin(async move { Ok(OAuthFetchResponse::json_response(200, &value)) })
    });
    let auth = OpenAIChatGPTOAuth::with_dependencies(
        fetch.clone(),
        VirtualClock::new(NOW as f64 * 1000.0),
    );
    (ui, auth, fetch)
}

fn options() -> LoginOptions {
    LoginOptions {
        get_device_id: Some(Arc::new(|| HOST.into())),
        ..Default::default()
    }
}

#[tokio::test]
async fn remote_paste_registers_rotates_and_revokes_issued_client() {
    let (ui, auth, fetch) = fixture("paste");
    let c = auth.login(ui.as_ref(), &options()).await.unwrap();
    assert_eq!(c.get_str("clientId"), Some(CLIENT));
    assert_eq!(c.get_str("issuer"), Some(ISSUER));
    assert_eq!(c.get_str("subject"), Some("person"));
    assert_eq!(c.get_str("email"), Some("user@example.com"));
    assert!(c.get("idToken").is_none());
    assert_eq!(
        authorization(&ui.events())["ext_agent_host_id"],
        format!("urn:uuid:{HOST}")
    );
    let end = c.get("expiresAt").unwrap().as_u64().unwrap() as f64;
    assert!((end - c.expires - 180_000.0).abs() < 1.0);
    assert_eq!(
        auth.to_auth(&c).await.unwrap().api_key.as_deref(),
        Some("access-fixture")
    );
    let signal = AbortScope::new();
    let next = auth.refresh(&c, &signal).await.unwrap();
    assert_eq!(next.get("scopes"), c.get("scopes"));
    assert_eq!(next.get("subject"), c.get("subject"));
    assert_eq!(next.refresh, "refresh-next");
    assert!(auth.revoke(&next, &signal).await);
    assert_eq!(fetch.request_count(), 4);
}

#[tokio::test]
async fn an_embedding_app_can_send_its_own_registration_name() {
    let (ui, auth, _) = fixture("custom-name");
    let options = LoginOptions {
        agent_name: Some("Kiana Desktop".into()),
        ..options()
    };
    auth.login(ui.as_ref(), &options).await.unwrap();
}

#[tokio::test]
async fn an_expired_code_gets_one_fresh_authorization_with_the_issued_client() {
    for case in ["expired-code", "always-expired"] {
        let (ui, auth, fetch) = fixture(case);
        let result = auth.login(ui.as_ref(), &options()).await;
        assert_eq!(result.is_ok(), case == "expired-code");
        let attempts: Vec<_> = ui
            .events()
            .iter()
            .filter(|e| matches!(e, AuthEvent::AuthUrl { .. }))
            .map(|event| authorization(std::slice::from_ref(event)))
            .collect();
        assert_eq!(attempts.len(), 2);
        assert_eq!(attempts[0]["client_id"], "dynamic_agent_client");
        assert_eq!(attempts[1]["client_id"], CLIENT);
        assert_eq!(
            attempts[0]["ext_agent_host_id"],
            attempts[1]["ext_agent_host_id"]
        );
        for field in ["nonce", "state", "code_challenge"] {
            assert_ne!(attempts[0][field], attempts[1][field]);
        }
        assert_eq!(fetch.request_count(), if result.is_ok() { 3 } else { 2 });
    }
}

#[tokio::test]
async fn loopback_accepts_browser_with_idle_preconnect() {
    let (ui, auth, _) = fixture("browser");
    tokio::time::timeout(Duration::from_secs(15), auth.login(ui.as_ref(), &options()))
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn validates_callback_before_exchanging_code() {
    for case in [
        "wrong-origin",
        "wrong-state",
        "duplicate",
        "dynamic",
        "missing-client",
    ] {
        let (ui, auth, fetch) = fixture(case);
        assert!(auth.login(ui.as_ref(), &options()).await.is_err(), "{case}");
        assert_eq!(fetch.request_count(), 0);
    }
}

#[tokio::test]
async fn rejects_incomplete_grants_and_unverified_identities() {
    for case in [
        "missing-direct",
        "unknown-key",
        "bad-signature",
        "expired",
        "wrong-nonce",
        "wrong-issuer",
        "wrong-audience",
        "missing-azp",
    ] {
        let (ui, auth, _) = fixture(case);
        let err = auth
            .login(ui.as_ref(), &options())
            .await
            .expect_err(case)
            .to_string();
        assert!(!err.contains("access-fixture") && !err.contains("refresh-fixture"));
    }
}

#[tokio::test]
async fn refresh_must_preserve_the_direct_grant_and_subject() {
    for case in ["changed-on-refresh", "dropped-scope", "missing-refresh"] {
        let (ui, auth, _) = fixture(case);
        let saved = auth.login(ui.as_ref(), &options()).await.unwrap();
        assert!(auth.refresh(&saved, &AbortScope::new()).await.is_err());
    }
}

#[tokio::test]
async fn reauthorization_reuses_registration_but_does_not_cache_tokens_in_the_profile() {
    let root = std::env::temp_dir().join(format!("kiana-accounts-{}", uuid::Uuid::new_v4()));
    let opts = LoginOptions {
        registration_dir: Some(root.clone()),
        ..Default::default()
    };
    let mut prior = None::<Query>;
    for case in ["paste", "again", "other-subject"] {
        let (ui, auth, _) = fixture(case);
        let result = auth.login(ui.as_ref(), &opts).await;
        assert_eq!(
            result.is_ok(),
            case != "other-subject",
            "{case}: {:?}",
            result.err()
        );
        let q = authorization(&ui.events());
        if let Some(previous) = prior {
            assert_eq!(q["client_id"], CLIENT);
            assert_eq!(q["ext_agent_host_id"], previous["ext_agent_host_id"]);
            for key in ["nonce", "state", "code_challenge"] {
                assert_ne!(q[key], previous[key]);
            }
        } else {
            assert_eq!(q["client_id"], "dynamic_agent_client");
        }
        prior = Some(q);
    }
    let paths: Vec<_> = std::fs::read_dir(&root)
        .unwrap()
        .map(|it| it.unwrap().path())
        .collect();
    assert_eq!(paths.len(), 2);
    for path in paths {
        let bytes = std::fs::read_to_string(&path).unwrap();
        assert!(
            !bytes.contains("access-fixture")
                && !bytes.contains("refresh-fixture")
                && !bytes.contains("eyJ")
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o077,
                0
            );
        }
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn cancelled_or_unregistered_sessions_do_not_send_tokens() {
    let (ui, auth, fetch) = fixture("paste");
    let signal = AbortScope::new();
    signal.abort();
    let cancelled = MockInteraction::new(signal);
    assert!(auth.login(cancelled.as_ref(), &options()).await.is_err());
    assert!(
        auth.login(ui.as_ref(), &LoginOptions::default())
            .await
            .is_err()
    );
    let old = OAuthCredential::new("expired", "stale", 0.0);
    assert!(auth.to_auth(&old).await.is_err());
    assert!(auth.refresh(&old, &AbortScope::new()).await.is_err());
    assert_eq!(fetch.request_count(), 0);
}
