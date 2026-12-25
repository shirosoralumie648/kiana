use std::fs;
use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::Arc;
use std::time::Duration;

use kiana_core::http_dispatcher::{
    HttpDispatcherError, HttpDispatcherErrorCode, TlsEnvInput, TlsErrorCode, TlsOptions,
    TlsSettingsInput, apply_http_proxy_settings_override, configure_http_dispatcher,
    configure_http_dispatcher_with_tls, http_idle_read_timeout, redirect_manual_http_client,
    resolve_tls_options, shared_http_client, try_shared_http_client,
};
use rustls::server::WebPkiClientVerifier;
use rustls::{RootCertStore, ServerConfig};
use rustls_pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, pem::PemObject};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio::time::timeout;
use tokio_rustls::TlsAcceptor;

const BODY: &str = "Kiana TLS loopback";
const IDLE_MS: i64 = 3_000;
const TEST_BUDGET: Duration = Duration::from_secs(12);
const CHILD: &str = "KIANA_HTTP_TLS_TEST_CHILD";
const CA: &str = "ca.pem";
const ALT_CA: &str = "alt_ca.pem";
const CERT: &str = "client.pem";
const KEY: &str = "client.key.pem";

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/tls")
        .join(name)
}

fn ca_settings() -> TlsSettingsInput {
    TlsSettingsInput {
        ca_file: Some(fixture(CA)),
        ..TlsSettingsInput::default()
    }
}

fn mtls_settings() -> TlsSettingsInput {
    TlsSettingsInput {
        client_cert: Some(fixture(CERT)),
        client_key: Some(fixture(KEY)),
        ..ca_settings()
    }
}

fn child(name: &str) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", test_name!(name), "--nocapture"]);
    for key in [
        "http_proxy",
        "HTTP_PROXY",
        "https_proxy",
        "HTTPS_PROXY",
        "no_proxy",
        "NO_PROXY",
        "NODE_EXTRA_CA_CERTS",
        "CLAUDE_CODE_CLIENT_CERT",
        "CLAUDE_CODE_CLIENT_KEY",
        "CLAUDE_CODE_CLIENT_KEY_PASSPHRASE",
    ] {
        command.env_remove(key);
    }
    command.env(CHILD, name);
    command
}

fn in_child(name: &str) -> bool {
    std::env::var(CHILD).as_deref() == Ok(name)
}

fn assert_child_passed(output: Output) {
    assert!(
        output.status.success(),
        "child status: {}\n{}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn run_loopback(test: impl Future<Output = ()>) {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            timeout(TEST_BUDGET, test)
                .await
                .expect("TLS test timed out");
        });
}

// Every network case gets its own dispatcher slot and a controlled environment.
macro_rules! loopback_test {
    ($(#[$meta:meta])* $name:ident, $body:block) => {
        loopback_test!($(#[$meta])* $name, [], $body);
    };
    ($(#[$meta:meta])* $name:ident, [$(($key:literal, $value:expr)),* $(,)?], $body:block) => {
        $(#[$meta])*
        #[test]
        fn $name() {
            if in_child(stringify!($name)) {
                run_loopback(async $body);
            } else {
                let command = &mut child(stringify!($name));
                $(command.env($key, $value);)*
                assert_child_passed(command.output().unwrap());
            }
        }
    };
}

struct Server {
    addr: SocketAddr,
    task: JoinHandle<(TcpListener, io::Result<()>)>,
}

impl Server {
    async fn start(alternate_ca: bool, require_client_cert: bool) -> Self {
        let cert = if alternate_ca {
            include_bytes!("fixtures/tls/alt_server.crt.der").as_slice()
        } else {
            include_bytes!("fixtures/tls/server.crt.der").as_slice()
        };
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
            include_bytes!("fixtures/tls/server.key.der").as_slice(),
        ));
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let builder = ServerConfig::builder_with_provider(Arc::clone(&provider))
            .with_safe_default_protocol_versions()
            .unwrap();
        let builder = if require_client_cert {
            let mut roots = RootCertStore::empty();
            roots
                .add(CertificateDer::from_pem_slice(include_bytes!("fixtures/tls/ca.pem")).unwrap())
                .unwrap();
            let verifier = WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider)
                .build()
                .unwrap();
            builder.with_client_cert_verifier(verifier)
        } else {
            builder.with_no_client_auth()
        };
        let config = builder
            .with_single_cert(vec![CertificateDer::from(cert)], key)
            .unwrap();
        let acceptor = TlsAcceptor::from(Arc::new(config));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let result = async {
                let mut socket = acceptor.accept(socket).await?;
                let headers = read_headers(&mut socket).await?;
                assert!(headers.starts_with(b"GET / HTTP/1.1\r\n"));
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{BODY}",
                    BODY.len()
                );
                socket.write_all(response.as_bytes()).await?;
                socket.shutdown().await
            }
            .await;
            (listener, result)
        });
        Self { addr, task }
    }

    fn url(&self) -> String {
        format!("https://{}/", self.addr)
    }

    async fn assert_one_connection(self, expected_success: bool) {
        let (listener, result) = self.task.await.unwrap();
        assert_eq!(result.is_ok(), expected_success, "{result:?}");
        assert!(
            timeout(Duration::from_millis(30), listener.accept())
                .await
                .is_err(),
            "unexpected second connection"
        );
    }
}

async fn read_headers(socket: &mut (impl AsyncRead + Unpin)) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    while bytes.len() < 8192 {
        bytes.push(socket.read_u8().await?);
        if bytes.ends_with(b"\r\n\r\n") {
            return Ok(bytes);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "headers too long",
    ))
}

fn configure(tls: &TlsOptions) -> Arc<reqwest::Client> {
    configure_http_dispatcher_with_tls(IDLE_MS, tls).expect("configure dispatcher")
}

async fn assert_response(client: &reqwest::Client, url: &str) {
    let response = client
        .get(url)
        .send()
        .await
        .unwrap_or_else(|error| panic!("HTTPS request failed: {error:?}"));
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    assert_eq!(response.bytes().await.unwrap().as_ref(), BODY.as_bytes());
}

loopback_test!(ca_file_adds_trust_anchor, {
    let tls = resolve_tls_options(&ca_settings(), &TlsEnvInput::default()).unwrap();
    assert!(tls.merges_platform_roots);
    assert_eq!(tls.extra_roots.len(), 1);
    let server = Server::start(false, false).await;
    assert_response(&configure(&tls), &server.url()).await;
    server.assert_one_connection(true).await;
});

loopback_test!(untrusted_ca_server_is_rejected, {
    let tls = resolve_tls_options(&ca_settings(), &TlsEnvInput::default()).unwrap();
    let server = Server::start(true, false).await;
    let error = configure(&tls).get(server.url()).send().await.unwrap_err();
    assert!(format!("{error:?}").to_lowercase().contains("certificate"));
    server.assert_one_connection(false).await;
});

loopback_test!(
    node_extra_ca_certs_env_is_honored,
    [("NODE_EXTRA_CA_CERTS", fixture(CA))],
    {
        let tls =
            resolve_tls_options(&TlsSettingsInput::default(), &TlsEnvInput::from_env()).unwrap();
        assert_eq!(tls.extra_roots.len(), 1);
        assert!(tls.warnings.is_empty());
        let server = Server::start(false, false).await;
        assert_response(&configure(&tls), &server.url()).await;
        server.assert_one_connection(true).await;
    }
);

loopback_test!(
    settings_and_env_ca_files_are_both_loaded,
    [("NODE_EXTRA_CA_CERTS", fixture(ALT_CA))],
    {
        let tls = resolve_tls_options(&ca_settings(), &TlsEnvInput::from_env()).unwrap();
        assert_eq!(tls.extra_roots.len(), 2);
        assert!(tls.warnings.is_empty());
        let bundle = tempfile::NamedTempFile::new().unwrap();
        let mut pem = fs::read(fixture(CA)).unwrap();
        pem.extend(fs::read(fixture(ALT_CA)).unwrap());
        fs::write(bundle.path(), pem).unwrap();
        let bundled = resolve_tls_options(
            &TlsSettingsInput {
                ca_file: Some(bundle.path().into()),
                ..TlsSettingsInput::default()
            },
            &TlsEnvInput::default(),
        )
        .unwrap();
        assert_eq!(bundled.extra_roots.len(), 2);
        for tls in [tls, bundled] {
            let client = configure(&tls);
            for alternate in [false, true] {
                let server = Server::start(alternate, false).await;
                assert_response(&client, &server.url()).await;
                server.assert_one_connection(true).await;
            }
        }
    }
);

#[test]
fn bad_env_ca_is_fatal() {
    let env = TlsEnvInput {
        extra_ca_certs: Some(fixture("missing.pem")),
        ..TlsEnvInput::default()
    };
    let error = resolve_tls_options(&ca_settings(), &env).unwrap_err();
    assert_eq!(error.code, TlsErrorCode::CaReadFailed);
    assert!(error.message.contains("NODE_EXTRA_CA_CERTS"));
}

#[test]
fn bad_settings_ca_is_fatal() {
    let temp = tempfile::tempdir().unwrap();
    let bad_pem = temp.path().join("bad.pem");
    for (path, content, expected) in [
        (temp.path().join("missing.pem"), None, "tls_ca_read_failed"),
        (temp.path().to_owned(), None, "tls_ca_read_failed"),
        (bad_pem.clone(), Some(""), "tls_ca_parse_failed"),
        (
            bad_pem.clone(),
            Some("<html>missing</html>"),
            "tls_ca_parse_failed",
        ),
        (
            bad_pem,
            Some("-----BEGIN CERTIFICATE-----\nYWJj\n-----END CERTIFICATE-----\n"),
            "tls_ca_parse_failed",
        ),
    ] {
        if let Some(content) = content {
            fs::write(&path, content).unwrap();
        }
        let error = resolve_tls_options(
            &TlsSettingsInput {
                ca_file: Some(path.clone()),
                ..TlsSettingsInput::default()
            },
            &TlsEnvInput::default(),
        )
        .unwrap_err();
        assert_eq!(error.code.as_str(), expected);
        assert!(error.message.contains("http.caFile"));
        assert!(error.message.contains(&*path.to_string_lossy()));
    }
}

#[cfg(unix)]
#[test]
fn settings_ca_permission_denied_is_fatal() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::NamedTempFile::new().unwrap();
    fs::copy(fixture(CA), temp.path()).unwrap();
    fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read(temp.path()).is_ok() {
        eprintln!("EACCES case requires an unprivileged user");
        return;
    }
    let error = resolve_tls_options(
        &TlsSettingsInput {
            ca_file: Some(temp.path().into()),
            ..TlsSettingsInput::default()
        },
        &TlsEnvInput::default(),
    )
    .unwrap_err();
    assert_eq!(error.code.as_str(), "tls_ca_read_failed");
    assert!(error.message.contains("http.caFile"));
    assert!(error.message.contains(&*temp.path().to_string_lossy()));
}

#[test]
fn untrusted_project_ca_warns_and_is_ignored() {
    let tls = resolve_tls_options(
        &TlsSettingsInput {
            ca_file: Some(fixture("missing.pem")),
            ca_from_untrusted_project: true,
            ..TlsSettingsInput::default()
        },
        &TlsEnvInput {
            extra_ca_certs: Some(fixture(ALT_CA)),
            ..TlsEnvInput::default()
        },
    )
    .unwrap();
    assert_eq!(tls.warnings.len(), 1);
    assert!(tls.warnings[0].contains("http.caFile"));
    assert!(tls.warnings[0].contains("untrusted project"));
    assert_eq!(tls.extra_roots.len(), 1);
}

loopback_test!(mtls_client_certificate_is_presented, {
    let tls = resolve_tls_options(&mtls_settings(), &TlsEnvInput::default()).unwrap();
    assert!(tls.client_identity.is_some());
    let debug = format!("{tls:?}");
    assert!(!debug.contains("BEGIN"));
    assert!(!debug.contains("client.key.pem"));
    let server = Server::start(false, true).await;
    assert_response(&configure(&tls), &server.url()).await;
    server.assert_one_connection(true).await;
});

loopback_test!(mtls_missing_client_cert_fails_handshake, {
    let tls = resolve_tls_options(&ca_settings(), &TlsEnvInput::default()).unwrap();
    let server = Server::start(false, true).await;
    let error = configure(&tls).get(server.url()).send().await.unwrap_err();
    assert!(format!("{error:?}").to_lowercase().contains("certificate"));
    server.assert_one_connection(false).await;
});

#[test]
fn client_cert_requires_key() {
    let error = resolve_tls_options(
        &TlsSettingsInput {
            client_cert: Some(fixture(CERT)),
            ..TlsSettingsInput::default()
        },
        &TlsEnvInput::default(),
    )
    .unwrap_err();
    assert_eq!(error.code.as_str(), "tls_client_key_read_failed");
    assert!(
        error
            .message
            .contains("http.clientCert and http.clientKey must be provided together")
    );
}

#[test]
fn client_key_requires_cert() {
    let error = resolve_tls_options(
        &TlsSettingsInput {
            client_key: Some(fixture(KEY)),
            ..TlsSettingsInput::default()
        },
        &TlsEnvInput::default(),
    )
    .unwrap_err();
    assert_eq!(error.code.as_str(), "tls_client_cert_read_failed");
    assert!(error.message.contains("must be provided together"));
}

#[test]
fn nonexistent_identity_paths_have_distinct_error_codes() {
    let missing = fixture("missing.pem");
    for (cert, key, expected, setting) in [
        (
            missing.clone(),
            fixture(KEY),
            "tls_client_cert_read_failed",
            "http.clientCert",
        ),
        (
            fixture(CERT),
            missing.clone(),
            "tls_client_key_read_failed",
            "http.clientKey",
        ),
    ] {
        let error = resolve_tls_options(
            &TlsSettingsInput {
                client_cert: Some(cert),
                client_key: Some(key),
                ..TlsSettingsInput::default()
            },
            &TlsEnvInput::default(),
        )
        .unwrap_err();
        assert_eq!(error.code.as_str(), expected);
        assert!(error.message.contains(setting));
        assert!(error.message.contains(&*missing.to_string_lossy()));
    }
}

#[test]
fn mismatched_client_key_is_rejected_at_config_time() {
    let error = resolve_tls_options(
        &TlsSettingsInput {
            client_key: Some(fixture("mismatched_client.key.pem")),
            ..mtls_settings()
        },
        &TlsEnvInput::default(),
    )
    .unwrap_err();
    assert_eq!(error.code.as_str(), "tls_client_key_read_failed");
    assert!(error.message.contains("http.clientCert"));
    assert!(error.message.contains("http.clientKey"));
}

loopback_test!(
    client_cert_env_compat,
    [
        ("CLAUDE_CODE_CLIENT_CERT", fixture(CERT)),
        ("CLAUDE_CODE_CLIENT_KEY", fixture(KEY)),
    ],
    {
        let tls = resolve_tls_options(&ca_settings(), &TlsEnvInput::from_env()).unwrap();
        let server = Server::start(false, true).await;
        assert_response(&configure(&tls), &server.url()).await;
        server.assert_one_connection(true).await;
    }
);

loopback_test!(
    settings_override_env,
    [
        ("CLAUDE_CODE_CLIENT_CERT", fixture("missing-cert.pem")),
        ("CLAUDE_CODE_CLIENT_KEY", fixture("missing-key.pem")),
        ("CLAUDE_CODE_CLIENT_KEY_PASSPHRASE", "ignore-env"),
    ],
    {
        let tls = resolve_tls_options(&mtls_settings(), &TlsEnvInput::from_env()).unwrap();
        assert!(
            tls.warnings
                .iter()
                .all(|warning| !warning.contains("CLAUDE_CODE"))
        );
        let server = Server::start(false, true).await;
        assert_response(&configure(&tls), &server.url()).await;
        server.assert_one_connection(true).await;
    }
);

loopback_test!(
    #[cfg(unix)]
    world_readable_key_warns,
    {
        use std::os::unix::fs::PermissionsExt;

        let key = tempfile::NamedTempFile::new().unwrap();
        fs::copy(fixture(KEY), key.path()).unwrap();
        let settings = TlsSettingsInput {
            client_key: Some(key.path().into()),
            ..mtls_settings()
        };
        fs::set_permissions(key.path(), fs::Permissions::from_mode(0o600)).unwrap();
        let private = resolve_tls_options(&settings, &TlsEnvInput::default()).unwrap();
        assert!(private.warnings.is_empty());
        fs::set_permissions(key.path(), fs::Permissions::from_mode(0o644)).unwrap();
        let tls = resolve_tls_options(&settings, &TlsEnvInput::default()).unwrap();
        assert_eq!(tls.warnings.len(), 1);
        assert!(tls.warnings[0].contains("client key is world-readable"));
        let server = Server::start(false, true).await;
        assert_response(&configure(&tls), &server.url()).await;
        server.assert_one_connection(true).await;
    }
);

#[test]
fn encrypted_key_is_rejected_with_clear_error() {
    let encrypted = fixture("encrypted_client.key.pem");
    let settings = TlsSettingsInput {
        client_key: Some(encrypted.clone()),
        ..mtls_settings()
    };
    let error = resolve_tls_options(&settings, &TlsEnvInput::default()).unwrap_err();
    assert_eq!(error.code.as_str(), "tls_client_key_encrypted");
    assert!(
        error
            .message
            .contains("passphrase-encrypted client keys are not supported")
    );
    assert!(error.message.contains("http.clientKey"));

    let passphrase = "fixture-passphrase-marker";
    let error = resolve_tls_options(
        &TlsSettingsInput {
            client_key_passphrase: Some(passphrase.into()),
            ..mtls_settings()
        },
        &TlsEnvInput::default(),
    )
    .unwrap_err();
    assert_eq!(error.code.as_str(), "tls_client_key_encrypted");
    assert!(
        error
            .message
            .contains("http.clientKeyPassphrase is unsupported")
    );
    assert!(!error.to_string().contains(passphrase));

    let env = TlsEnvInput {
        client_cert: Some(fixture(CERT)),
        client_key: Some(encrypted),
        ..TlsEnvInput::default()
    };
    let error = resolve_tls_options(&ca_settings(), &env).unwrap_err();
    assert_eq!(error.code, TlsErrorCode::ClientKeyEncrypted);
    assert!(error.message.contains("CLAUDE_CODE_CLIENT_KEY"));
    assert!(
        error
            .message
            .contains("passphrase-encrypted client keys are not supported")
    );
}

#[test]
fn detects_encrypted_pem_headers_without_matching_key_file_comments() {
    let key = tempfile::NamedTempFile::new().unwrap();
    let settings = TlsSettingsInput {
        client_key: Some(key.path().into()),
        ..mtls_settings()
    };
    let mut pem = b"# ENCRYPTED is a comment, not a PEM header\n".to_vec();
    pem.extend(fs::read(fixture(KEY)).unwrap());
    fs::write(key.path(), pem).unwrap();
    let tls = resolve_tls_options(&settings, &TlsEnvInput::default()).unwrap();
    assert!(tls.client_identity.is_some());

    fs::write(
        key.path(),
        b"-----BEGIN RSA PRIVATE KEY-----\r\nProc-Type: 4, ENCRYPTED\r\n\r\nAA==\r\n-----END RSA PRIVATE KEY-----\r\n",
    )
    .unwrap();
    let error = resolve_tls_options(&settings, &TlsEnvInput::default()).unwrap_err();
    assert_eq!(error.code, TlsErrorCode::ClientKeyEncrypted);
}

#[test]
fn incomplete_or_unreadable_env_identity_is_fatal() {
    for (env, code) in [
        (
            TlsEnvInput {
                client_key: Some(fixture(KEY)),
                ..TlsEnvInput::default()
            },
            "tls_client_cert_read_failed",
        ),
        (
            TlsEnvInput {
                client_cert: Some(fixture(CERT)),
                client_key: Some(fixture("missing.pem")),
                ..TlsEnvInput::default()
            },
            "tls_client_key_read_failed",
        ),
    ] {
        let error = resolve_tls_options(&ca_settings(), &env).unwrap_err();
        assert_eq!(error.code.as_str(), code);
    }
}

#[test]
fn tls_options_coexist_with_proxy_and_timeouts() {
    let name = "tls_options_coexist_with_proxy_and_timeouts";
    run_loopback(async {
        if in_child(name) {
            let tls = resolve_tls_options(&mtls_settings(), &TlsEnvInput::default()).unwrap();
            configure(&tls);
            configure_http_dispatcher(IDLE_MS + 1).unwrap();
            let client = redirect_manual_http_client().unwrap();
            assert_eq!(
                http_idle_read_timeout(),
                Some(Duration::from_millis(IDLE_MS as u64 + 1))
            );
            assert_response(&client, &std::env::var("KIANA_HTTP_TLS_TEST_URL").unwrap()).await;
            return;
        }

        let server = Server::start(false, true).await;
        let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_url = format!("http://{}", proxy.local_addr().unwrap());
        let target = server.addr;
        let relay = tokio::spawn(async move {
            let (mut downstream, _) = proxy.accept().await.unwrap();
            let headers = read_headers(&mut downstream).await.unwrap();
            let connect = format!("CONNECT {target} HTTP/1.1\r\n");
            assert!(headers.starts_with(connect.as_bytes()), "{headers:?}");
            let mut upstream = TcpStream::connect(target).await.unwrap();
            downstream
                .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .await
                .unwrap();
            tokio::io::copy_bidirectional(&mut downstream, &mut upstream)
                .await
                .unwrap();
        });
        let mut command = child(name);
        command
            .env("HTTP_PROXY", proxy_url)
            .env("KIANA_HTTP_TLS_TEST_URL", server.url());
        assert_child_passed(
            tokio::task::spawn_blocking(move || command.output())
                .await
                .unwrap()
                .unwrap(),
        );
        relay.await.unwrap();
        server.assert_one_connection(true).await;
    });
}

loopback_test!(timeout_reconfigure_retains_shared_tls, {
    let tls = resolve_tls_options(&mtls_settings(), &TlsEnvInput::default()).unwrap();
    let original = configure(&tls);
    configure_http_dispatcher(IDLE_MS + 1).unwrap();
    let client = try_shared_http_client().unwrap();
    assert!(!Arc::ptr_eq(&original, &client));
    let server = Server::start(false, true).await;
    assert_response(&client, &server.url()).await;
    server.assert_one_connection(true).await;
});

loopback_test!(
    invalid_tls_environment_is_reported_by_startup_and_client_access,
    [("NODE_EXTRA_CA_CERTS", fixture("missing.pem"))],
    {
        let error = try_shared_http_client().unwrap_err();
        assert_eq!(
            error.code(),
            HttpDispatcherErrorCode::Tls(TlsErrorCode::CaReadFailed)
        );
        assert_eq!(redirect_manual_http_client().unwrap_err(), error);
        assert_eq!(configure_http_dispatcher(IDLE_MS).unwrap_err(), error);
    }
);

fn reject_invalid_proxy_configuration() -> HttpDispatcherError {
    configure_http_dispatcher(IDLE_MS).unwrap();
    apply_http_proxy_settings_override("http://");
    let error = configure_http_dispatcher(IDLE_MS).unwrap_err();
    assert_eq!(error.code(), HttpDispatcherErrorCode::InvalidProxyUrl);
    assert_eq!(try_shared_http_client().unwrap_err(), error);
    assert_eq!(redirect_manual_http_client().unwrap_err(), error);
    error
}

async fn assert_legacy_client_rejects(authority: &str, error: &HttpDispatcherError) {
    for scheme in ["http", "https"] {
        let request_error = shared_http_client()
            .get(format!("{scheme}://{authority}"))
            .timeout(Duration::from_secs(1))
            .send()
            .await
            .unwrap_err();
        let mut source = std::error::Error::source(&request_error);
        while let Some(current) = source {
            if current.downcast_ref::<HttpDispatcherError>() == Some(error) {
                break;
            }
            source = current.source();
        }
        assert!(source.is_some(), "{request_error:?}");
    }
}

loopback_test!(
    invalid_proxy_reports_legacy_request_errors_and_can_recover,
    {
        let error = reject_invalid_proxy_configuration();
        assert_legacy_client_rejects("127.0.0.1:1", &error).await;
        apply_http_proxy_settings_override("");
        configure_http_dispatcher(IDLE_MS).unwrap();
        assert!(try_shared_http_client().is_ok());
        assert!(redirect_manual_http_client().is_ok());
    }
);

loopback_test!(
    invalid_proxy_configuration_blocks_connection_to_numeric_origins,
    {
        let error = reject_invalid_proxy_configuration();
        let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
        assert_legacy_client_rejects(&origin.local_addr().unwrap().to_string(), &error).await;
        assert!(
            timeout(Duration::from_millis(30), origin.accept())
                .await
                .is_err()
        );
    }
);

loopback_test!(same_tls_config_reuses_shared_client, {
    let first = configure(&resolve_tls_options(&ca_settings(), &TlsEnvInput::default()).unwrap());
    let second = configure(&resolve_tls_options(&ca_settings(), &TlsEnvInput::default()).unwrap());
    assert!(Arc::ptr_eq(&first, &second));
    assert!(Arc::ptr_eq(&second, &shared_http_client()));
});

loopback_test!(tls_file_change_rebuilds_shared_client, {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("active.pem");
    let settings = |ca_file| TlsSettingsInput {
        ca_file: Some(ca_file),
        ..TlsSettingsInput::default()
    };
    let resolve = |path| resolve_tls_options(&settings(path), &TlsEnvInput::default()).unwrap();
    fs::copy(fixture(CA), &path).unwrap();
    let first = configure(&resolve(path.clone()));
    fs::copy(fixture(ALT_CA), &path).unwrap();
    let second = configure(&resolve(path));
    assert!(!Arc::ptr_eq(&first, &second));
    assert!(Arc::ptr_eq(&second, &shared_http_client()));

    let third_tls = resolve(fixture(ALT_CA));
    let third = configure(&third_tls);
    assert!(
        !Arc::ptr_eq(&second, &third),
        "identical bytes at a new path"
    );
    assert!(Arc::ptr_eq(&third, &shared_http_client()));

    let changed_timeout = configure_http_dispatcher_with_tls(IDLE_MS + 1, &third_tls).unwrap();
    assert!(!Arc::ptr_eq(&third, &changed_timeout));
    assert!(configure_http_dispatcher_with_tls(-1, &third_tls).is_err());
    assert!(Arc::ptr_eq(&changed_timeout, &shared_http_client()));
});
