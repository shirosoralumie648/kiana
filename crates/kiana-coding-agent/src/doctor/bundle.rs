use std::collections::BTreeSet;
use std::fs::{self, DirBuilder, File};
use std::io;
use std::path::{Path, PathBuf};

use kiana_ai::env_api_keys::find_env_keys;
use kiana_ai::providers::catalog::provider_ids;
use kiana_core::redact::{RedactionSummary, redact, redact_with_summary};
use kiana_core::zip::{ZipEntry, write_zip_archive};
use serde_json::{Value, json};

use super::error_codes::{IDE_LOCAL_CODES, doctor_codes, for_check, from_log_line};
use super::health::{LspHealth, lsp_health, sidecar_check};
use super::logs::RecentLogs;
use super::{
    Check, CheckStatus, ConfigLayerView, TerminalInfo, collect_checks_and_config,
    collect_config_checks, collect_config_layers, diagnostic_env_snapshot, env_internal_family,
    env_registry, summarize,
};

const MANIFEST: &str = "manifest.json";
const CHECKS: &str = "doctor_checks.json";
const LOG: &str = "logs/recent.log";
const REDACTION: &str = "redaction_report.json";

pub(super) struct Bundle {
    manifest: Value,
    checks: Value,
    log: String,
    redaction: Value,
}

impl Bundle {
    pub(super) async fn collect(agent_dir: &Path, cwd: &Path) -> Self {
        let environment = diagnostic_env_snapshot();
        let sensitive = environment
            .iter()
            .filter(|(name, value)| {
                !value.is_empty()
                    && (name.starts_with("KIANA_MCP_")
                        || env_internal_family(name).is_some_and(|family| family.secret)
                        || env_registry().iter().any(|spec| {
                            spec.secret && (spec.name == *name || spec.aliases.contains(name))
                        }))
            })
            .map(|(_, value)| value)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let mut redactor = Redactor {
            sensitive: &sensitive,
            summary: RedactionSummary::default(),
        };
        let recent = RecentLogs::collect(agent_dir);
        let log = redactor.text(&recent.text);
        let observed: BTreeSet<_> = log.lines().flat_map(from_log_line).collect();

        let environment_providers = provider_ids()
            .iter()
            .filter(|provider| find_env_keys(provider, None).is_some())
            .count();
        let (mut checks, config) = collect_checks_and_config(agent_dir, cwd, true).await;
        if let Some(auth) = checks.iter_mut().find(|check| check.name == "auth")
            && auth.status == CheckStatus::Warn
            && environment_providers > 0
        {
            *auth = Check::ok(
                "auth",
                format!(
                    "API credential variables configured for {environment_providers} providers"
                ),
            );
        }
        checks.extend(collect_config_checks(agent_dir));
        let lsp = lsp_health(&config, cwd);
        let sidecar = sidecar_check(cwd);
        let manifest = manifest(
            &collect_config_layers(cwd),
            &checks,
            &lsp,
            &sidecar,
            environment_providers,
            &mut redactor,
        );
        checks.extend([lsp.check, sidecar]);
        let mut rows: Vec<_> = checks
            .iter()
            .map(|check| check_row(check, &mut redactor))
            .collect();
        let summary = redactor.summary;
        let credential_count = summary.total() - summary.home_paths;
        let redaction_check = if credential_count > 0 {
            Check::warn(
                "redaction",
                format!("{credential_count} credential occurrences masked"),
                "review the redaction report before sharing the bundle",
            )
        } else {
            Check::ok("redaction", "no credential patterns detected")
        };
        rows.push(check_row(&redaction_check, &mut redactor));
        checks.push(redaction_check);
        let status = summarize(&checks);
        Self {
            manifest,
            checks: json!({
                "ok": status.fail == 0,
                "summary": { "ok": status.ok, "warn": status.warn, "fail": status.fail },
                "checks": rows,
                "observed_error_codes": observed,
                "known_doctor_error_codes": doctor_codes().collect::<BTreeSet<_>>(),
                "known_ide_local_error_codes": IDE_LOCAL_CODES,
            }),
            log,
            redaction: json!({
                "total": redactor.summary.total(),
                "categories": redactor.summary.categories(),
                "by_category": redactor.summary,
                "log": {
                    "lines": recent.lines,
                    "sources_read": recent.sources_read,
                    "sources_unreadable": recent.sources_unreadable,
                },
            }),
        }
    }

    pub(super) fn preview(&self) -> String {
        json_line(&json!({
            "format": "zip",
            "entries": [MANIFEST, CHECKS, LOG, REDACTION],
            "redaction": self.redaction,
        }))
    }

    pub(super) fn write_zip(self, destination: &Path) -> io::Result<()> {
        let entries = [
            json_entry(MANIFEST, &self.manifest),
            json_entry(CHECKS, &self.checks),
            ZipEntry {
                name: LOG.into(),
                data: self.log.into_bytes(),
            },
            json_entry(REDACTION, &self.redaction),
        ];
        let staging = StagingDirectory::new(destination)?;
        let archive = staging.0.join("bundle.zip");
        write_zip_archive(&archive, &entries)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&archive, fs::Permissions::from_mode(0o600))?;
        }
        File::options().write(true).open(&archive)?.sync_all()?;
        // Publish the completed archive without replacing an existing destination.
        fs::hard_link(&archive, destination)
    }
}

struct Redactor<'a> {
    sensitive: &'a [&'a str],
    summary: RedactionSummary,
}

impl Redactor<'_> {
    fn text(&mut self, text: &str) -> String {
        let (text, summary) = redact_with_summary(text, self.sensitive);
        self.summary.merge(summary);
        text
    }
}

fn manifest(
    layers: &ConfigLayerView,
    checks: &[Check],
    lsp: &LspHealth,
    sidecar: &Check,
    environment_providers: usize,
    redactor: &mut Redactor<'_>,
) -> Value {
    let terminal = TerminalInfo::detect();
    let config_layers: Vec<_> = layers
        .layers()
        .iter()
        .map(|layer| {
            json!({
                "source": layer.source.as_str(),
                "path": layer.path.as_deref().map(|path| redactor.text(&path.to_string_lossy())),
                "exists": layer.exists,
                "keys": layer.keys,
                "fingerprint": layer.fingerprint,
                "strict": layer.strict,
                "applied": layer.applied,
                "diagnostic_count": layer.diagnostics.len(),
            })
        })
        .collect();
    let check_status = |name| {
        checks
            .iter()
            .find(|check| check.name == name)
            .map(|check| check.status.json_label())
    };
    json!({
        "schema_version": 1,
        "version": env!("CARGO_PKG_VERSION"),
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "terminal": {
            "term": terminal.term.as_deref().map(|term| redactor.text(term)),
            "colorterm": terminal.colorterm.as_deref().map(|term| redactor.text(term)),
            "stdin_is_tty": terminal.stdin_is_tty,
            "stdout_is_tty": terminal.stdout_is_tty,
        },
        "config": {
            "fingerprint": layers.fingerprint(),
            "layers": config_layers,
        },
        "model_provider": {
            "models_status": check_status("models"),
            "authentication_status": check_status("auth"),
            "providers_with_environment_credentials": environment_providers,
        },
        "lsp": {
            "status": lsp.check.status.json_label(),
            "probe": "executable",
            "configured": lsp.configured,
            "available": lsp.available,
        },
        "sidecar": { "status": sidecar.status.json_label(), "probe": "executable" },
    })
}

fn check_row(check: &Check, redactor: &mut Redactor<'_>) -> Value {
    let mut row = json!({
        "name": check.name,
        "status": check.status.json_label(),
        "detail": redactor.text(&check.detail),
        "hint": check.hint.as_deref().map(|hint| redactor.text(hint)),
    });
    if let Some(code) = for_check(check) {
        row["code"] = Value::from(code);
    }
    row
}

fn json_line(value: &Value) -> String {
    format!("{}\n", kiana_json::js_object::stringify(value))
}

fn json_entry(name: &str, value: &Value) -> ZipEntry {
    ZipEntry {
        name: name.into(),
        data: json_line(value).into_bytes(),
    }
}

struct StagingDirectory(PathBuf);

impl StagingDirectory {
    fn new(destination: &Path) -> io::Result<Self> {
        let parent = destination
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut nonce = [0; 16];
        getrandom::fill(&mut nonce).map_err(io::Error::other)?;
        let path = parent.join(format!(".kiana-doctor-{:032x}", u128::from_ne_bytes(nonce)));
        create_private_directory(&path)?;
        Ok(Self(path))
    }
}

fn create_private_directory(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        DirBuilder::new().mode(0o700).create(path)
    }
    #[cfg(not(unix))]
    DirBuilder::new().create(path)
}

impl Drop for StagingDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.0.join("bundle.zip"));
        let _ = fs::remove_dir(&self.0);
    }
}

pub(super) fn export_error(error: io::Error) -> String {
    if error.kind() == io::ErrorKind::AlreadyExists {
        return "Error: bundle destination already exists; choose a new path".into();
    }
    format!(
        "Error: could not write doctor bundle: {}",
        redact(&error.to_string(), &[])
    )
}
