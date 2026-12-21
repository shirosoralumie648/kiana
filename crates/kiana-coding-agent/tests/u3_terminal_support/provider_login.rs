//! Exercise the real prompt, picker, provider, credential store and subsequent
//! CLI invocation. Only the OAuth HTTP issuer lives in the test process.
//! Each case runs in its own child to isolate the transport and terminal state.

use super::{Sandbox, Terminal, UNUSED_PROVIDER};
use aws_lc_rs::{
    rand::SystemRandom,
    rsa::{KeyPair, KeySize},
    signature::{KeyPair as _, RSA_PKCS1_SHA256},
};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD as B64},
};
use kiana_ai::auth::oauth::{
    OAuthFetchFn, OAuthFetchFuture, OAuthFetchRequest, OAuthFetchResponse, form_urldecode,
    set_default_oauth_fetch_for_tests,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    io::{Read, Write},
    net::TcpStream,
    process::Command,
    sync::{Arc, LazyLock},
    time::Duration,
};
use url::Url;

const CHILD: &str = "PROVIDER_LOGIN_TEST_CHILD";
const CLIENT: &str = "app_kiana_test_per_installation";
const KEY: &str = "sk-issuer-fixture-do-not-display";
const OPENROUTER: &str = "openrouter_callback_persists_a_usable_key";
const CHATGPT: &str = "chatgpt_cli_paste_saves_the_dynamic_registration";
static SIGNER: LazyLock<KeyPair> = LazyLock::new(|| KeyPair::generate(KeySize::Rsa2048).unwrap());

fn token(nonce: &str) -> String {
    let now = chrono::Utc::now().timestamp();
    let header = B64.encode(br#"{"alg":"RS256","kid":"test"}"#);
    let claims = json!({
        "iss":"https://auth.openai.com","aud":CLIENT, "sub":"user",
        "email":"person@example.org","exp":now+3600,"iat":now,"nonce":nonce
    });
    let input = format!(
        "{header}.{}",
        B64.encode(serde_json::to_vec(&claims).unwrap())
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
    format!("{input}.{}", B64.encode(signature))
}

fn issuer(request: OAuthFetchRequest) -> OAuthFetchFuture {
    let response = match request.url.as_str() {
        "https://openrouter.ai/api/v1/auth/keys" => {
            let body: Value = serde_json::from_str(&request.body_text()).unwrap();
            assert_eq!(body["code"], "callback-only");
            assert_eq!(body["code_challenge_method"], "S256");
            assert!(!body["code_verifier"].as_str().unwrap().is_empty());
            json!({"key":KEY})
        }
        "https://auth.openai.com/api/accounts/oauth/token" => {
            let form: HashMap<_, _> = form_urldecode(&request.body_text()).into_iter().collect();
            assert_eq!(form["client_id"], CLIENT);
            assert_eq!(form["grant_type"], "authorization_code");
            let nonce = form["code"].strip_prefix("fixture-").unwrap();
            json!({
                "access_token":KEY,"refresh_token":"test-rotation","expires_in":3600,
                "scope":"openid offline_access chatgpt.tokens.use.direct",
                "id_token":token(nonce)
            })
        }
        "https://auth.openai.com/.well-known/jwks.json" => {
            let k = SIGNER.public_key();
            json!({"keys":[{"kid":"test","use":"sig","kty":"RSA","alg":"RS256",
                    "n":B64.encode(k.modulus().big_endian_without_leading_zero()),
                    "e":B64.encode(k.exponent().big_endian_without_leading_zero())}]})
        }
        _ => panic!("unexpected issuer request"),
    };
    Box::pin(async move { Ok(OAuthFetchResponse::json_response(200, &response)) })
}

fn run_client(args: &[&str]) {
    set_default_oauth_fetch_for_tests(Some(Arc::new(OAuthFetchFn(issuer))));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    let result = local.block_on(&runtime, async {
        let args = args.iter().map(|s| s.to_string()).collect();
        let result = kiana_coding_agent::main(args, None).await;
        kiana_coding_agent::Output::process().flush().await;
        result
    });
    runtime.shutdown_background();
    assert_eq!(result, 0);
}

fn spawn(case: &str) -> (Sandbox, Terminal) {
    let sandbox = Sandbox::new(UNUSED_PROVIDER);
    let base = sandbox.command();
    let home = sandbox.project().parent().unwrap().join("agent");
    fs::write(home.join("settings.json"),r#"{"credentials":{"store":"file"},"defaultProvider":"fixture","defaultModel":"terminal-fixture"}"#).unwrap();
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .env_clear()
        .envs(
            base.get_envs()
                .filter_map(|(key, value)| value.map(|v| (key, v))),
        )
        .env_remove("KIANA_OFFLINE")
        .env("KIANA_TELEMETRY", "0")
        .env("SSH_CONNECTION", "loopback fixture")
        .env("KIANA_CLIPBOARD_OSC52", "1")
        .env("HTTPS_PROXY", "http://127.0.0.1:1")
        .env("HTTP_PROXY", "http://127.0.0.1:1")
        .env("NO_PROXY", "localhost,127.0.0.1")
        .env(CHILD, case)
        .current_dir(sandbox.project())
        .args(["--exact", &format!("provider_login::{case}"), "--nocapture"]);
    (sandbox, Terminal::spawn(command, 112, 30))
}

fn check_saved(sandbox: &Sandbox, id: &str) -> Value {
    let dir = sandbox.project().parent().unwrap().join("agent");
    let auth: Value = serde_json::from_slice(&fs::read(dir.join("auth.json")).unwrap()).unwrap();
    assert_eq!(auth[id]["type"], "oauth");
    assert_eq!(auth[id]["access"], KEY);
    let result = sandbox
        .command()
        .args(["auth", "status", "--provider", id, "--json"])
        .output()
        .unwrap();
    let status: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert!(result.status.success(), "{status}");
    assert_eq!(status["loggedIn"], true);
    assert_eq!(status["authMethod"], "oauth");
    assert!(!status.to_string().contains(KEY));
    if id == "openai" {
        assert_eq!(auth[id]["clientId"], CLIENT);
        assert_eq!(status["email"], "person@example.org");
        assert!(status["expiresAt"].is_number());
    }
    status
}

#[test]
fn chatgpt_cli_paste_saves_the_dynamic_registration() {
    if std::env::var(CHILD).as_deref() == Ok(CHATGPT) {
        return run_client(&["auth", "login", "--provider", "openai"]);
    }
    let (sandbox, mut terminal) = spawn(CHATGPT);
    terminal.wait_for_text("等待浏览器回调");
    let output = String::from_utf8_lossy(&terminal.output);
    let link = output
        .split_whitespace()
        .find(|s| s.starts_with("https://auth.openai.com/"))
        .unwrap();
    let url = Url::parse(link).unwrap();
    let fields: HashMap<_, _> = url.query_pairs().into_owned().collect();
    assert_eq!(fields["client_id"], "dynamic_agent_client");
    assert_eq!(fields["code_challenge_method"], "S256");
    let mut callback = Url::parse(&fields["redirect_uri"]).unwrap();
    callback
        .query_pairs_mut()
        .append_pair("code", &format!("fixture-{}", fields["nonce"]))
        .append_pair("state", &fields["state"])
        .append_pair("client_id", CLIENT);
    terminal.send(&format!("{callback}\r"));
    terminal.wait_for_text("Logged in to openai");
    terminal.wait_for_text("person@example.org");
    let output = String::from_utf8_lossy(&terminal.output);
    assert!(!output.contains("code=fixture-") && !output.contains(KEY));
    let status = check_saved(&sandbox, "openai");
    assert_eq!(status["loginMethod"], "用 ChatGPT 登录 · 已登录");
}

fn run_agent() {
    run_client(&[
        "--app",
        "agent",
        "--no-mcp",
        "--no-session",
        "--model",
        "fixture/terminal-fixture",
    ]);
}

fn copy_link(terminal: &mut Terminal) -> Url {
    terminal.wait_for_text("等待浏览器回调");
    terminal.send("c");
    terminal.wait_for_text("已复制");
    let output = String::from_utf8_lossy(&terminal.output);
    let payload = output
        .split_once("\x1b]52;c;")
        .unwrap()
        .1
        .split('\x07')
        .next()
        .unwrap();
    Url::parse(&String::from_utf8(STANDARD.decode(payload).unwrap()).unwrap()).unwrap()
}

fn close_models(terminal: &mut Terminal) {
    // The success note is also visible behind the model picker. Wait for
    // a fresh composer frame before sending the next escape sequence.
    terminal.output.clear();
    terminal.send("\x1b");
    terminal.wait_for_text("描述任务或提问");
}

#[test]
fn chatgpt_tui_reuses_the_selected_registration_and_shows_the_account() {
    const CASE: &str = "chatgpt_tui_reuses_the_selected_registration_and_shows_the_account";
    if std::env::var(CHILD).as_deref() == Ok(CASE) {
        return run_agent();
    }
    let (sandbox, mut terminal) = spawn(CASE);
    terminal.wait_for_text("描述任务");
    let mut first = None;
    for returning in [false, true] {
        terminal.output.clear();
        terminal.send("\x1b[200~/login openai\x1b[201~\r");
        terminal.wait_for_text("用 ChatGPT 登录");
        terminal.send("\r");
        if returning {
            terminal.wait_for_text("添加另一个 ChatGPT 账号");
            terminal.send("\r");
        }
        let url = copy_link(&mut terminal);
        assert_eq!(url.host_str(), Some("auth.openai.com"));
        let fields: HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(
            fields["client_id"],
            if returning {
                CLIENT
            } else {
                "dynamic_agent_client"
            }
        );
        assert_ne!(fields.contains_key("agent_name_hint"), returning);
        let host = &fields["ext_agent_host_id"];
        assert_eq!(first.get_or_insert_with(|| host.clone()), host);
        let mut callback = Url::parse(&fields["redirect_uri"]).unwrap();
        callback
            .query_pairs_mut()
            .append_pair("code", &format!("fixture-{}", fields["nonce"]))
            .append_pair("state", &fields["state"]);
        if !returning {
            callback.query_pairs_mut().append_pair("client_id", CLIENT);
        }
        terminal.output.clear();
        terminal.send(&format!("\x1b[200~{callback}\x1b[201~\r"));
        terminal.wait_for_text("person@example.org");
        terminal.wait_for_text("到期");
        let output = String::from_utf8_lossy(&terminal.output);
        assert!(!output.contains("code=fixture-") && !output.contains(KEY));
        check_saved(&sandbox, "openai");
        close_models(&mut terminal);
    }
    terminal.quit();
}

#[test]
fn openrouter_callback_persists_a_usable_key() {
    if std::env::var(CHILD).as_deref() == Ok(OPENROUTER) {
        return run_agent();
    }
    let (sandbox, mut terminal) = spawn(OPENROUTER);
    terminal.wait_for_text("描述任务");
    terminal.send("\x1b[200~/login openrouter\x1b[201~\r");
    terminal.wait_for_text("浏览器授权");
    terminal.send("\r");
    let url = copy_link(&mut terminal);
    assert_eq!(url.host_str(), Some("openrouter.ai"));
    let params: HashMap<_, _> = url.query_pairs().into_owned().collect();
    let callback = Url::parse(&params["callback_url"]).unwrap();
    assert_eq!(callback.host_str(), Some("127.0.0.1"));
    let mut socket = TcpStream::connect(("127.0.0.1", callback.port().unwrap())).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(15)))
        .unwrap();
    write!(
        socket,
        "GET {}?code=callback-only HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
        callback.path(),
        callback.port().unwrap()
    )
    .unwrap();
    let mut response = String::new();
    socket.read_to_string(&mut response).unwrap();
    assert!(response.contains("200 OK") && !response.contains(KEY));
    terminal.wait_for_text("已登录");
    assert!(!String::from_utf8_lossy(&terminal.output).contains(KEY));
    let status = check_saved(&sandbox, "openrouter");
    assert_eq!(status["loginMethod"], "浏览器授权 · 已登录");
    assert!(status.get("expiresAt").is_none());
    close_models(&mut terminal);
    terminal.quit();
}
