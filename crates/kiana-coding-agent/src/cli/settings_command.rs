//! 设置单键命令、原始文件诊断和 schema 导出，不启动资源加载或信任对话框。

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

use kiana_config::settings::audit::{self, ACTOR_CLI, AuditAction, AuditResult, ConfigAuditEntry};
use kiana_config::settings::layers::{ConfigLayerSource, ConfigLayers, LayerLoadError};
use kiana_config::settings::schema_meta::{generate_settings_schema, settings_schema_json};
use kiana_config::settings::strict::{
    Severity, StrictDiagnostic, StrictDiagnosticKind, suggest_nearest_key,
};
use kiana_config::settings::{
    ConfigLayersError, ConfigPaths, FileSettingsStorage, FingerprintExpectation, KeyValueInfo,
    PROJECT_NOT_TRUSTED_WRITE_MESSAGE, SettingsManager, SettingsManagerCreateOptions,
    SettingsScope, SettingsValueError, split_settings_key_path,
};
use kiana_config::trust::manager::ProjectTrustStore;
use kiana_core::config::APP_NAME;
use serde_json::{Map, Value, json};

use crate::cli::Output;
use crate::package_manager_cli::PackageCommandRuntimeOptions;

/// 未接管的参数继续交给备份、回滚和资源配置入口。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsCommandOutcome {
    NotHandled,
    Handled { exit_code: i32 },
}

#[derive(Clone, Copy)]
enum Command {
    Get,
    Set,
    Unset,
    Explain,
    Validate,
    Schema,
}

impl Command {
    fn is_write(self) -> bool {
        matches!(self, Self::Set | Self::Unset)
    }

    fn usage(self) -> String {
        let args = match self {
            Self::Get => "get <键> [--json] [--scope <作用域>]",
            Self::Set => {
                "set <键> (<值> [--string] | [<值>] --json-value <JSON>) [--json] [--scope <作用域>] [--approve] [--expected-fingerprint <指纹|none>]"
            }
            Self::Unset => {
                "unset <键> [--json] [--scope <作用域>] [--approve] [--expected-fingerprint <指纹|none>]"
            }
            Self::Explain => "explain <键> [--json] [--scope <作用域>]",
            Self::Validate => "validate [--json] [--scope <作用域>]",
            Self::Schema => "schema [--json] [--pretty] [--out <路径>]",
        };
        format!("用法：{APP_NAME} config {args}")
    }
}

enum Operation<'a> {
    Get(&'a str),
    Set(&'a str, Value),
    Unset(&'a str),
    Explain(&'a str),
    Validate,
}

struct CommandArgs<'a> {
    operation: Operation<'a>,
    scope: Option<SettingsScope>,
    approve: bool,
    expected: FingerprintExpectation,
}

struct CommandError {
    exit_code: i32,
    code: &'static str,
    message: String,
    details: Map<String, Value>,
}

impl CommandError {
    fn new(exit_code: i32, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            exit_code,
            code,
            message: message.into(),
            details: Map::new(),
        }
    }

    fn usage(message: impl Into<String>) -> Self {
        Self::new(2, "usage", message)
    }

    fn with_detail(mut self, name: &str, value: impl Into<Value>) -> Self {
        self.details.insert(name.into(), value.into());
        self
    }

    fn report(self, command: Command, json_output: bool, output: &Output) -> i32 {
        if json_output {
            let mut result = json!({ "ok": false, "code": self.code });
            let fields = result.as_object_mut().expect("错误输出为 JSON 对象");
            if self.exit_code != 3 {
                fields.insert("message".into(), json!(self.message));
            }
            fields.extend(self.details);
            output.write_line_stdout(&kiana_json::stringify(&result));
        }
        output.write_line_stderr(&self.message);
        if self.exit_code == 2 {
            output.write_line_stderr(&command.usage());
        }
        self.exit_code
    }
}

fn parse_scope(scope: &str) -> Result<SettingsScope, CommandError> {
    Ok(match scope {
        "global" | "user" => SettingsScope::Global,
        "project" => SettingsScope::Project,
        "local" => SettingsScope::Local,
        "system" => SettingsScope::System,
        "managed" => SettingsScope::Managed,
        "enterprise" => SettingsScope::Enterprise,
        "builtin" => SettingsScope::Builtin,
        "cli-flag" => SettingsScope::CliFlag,
        "session" => SettingsScope::Session,
        _ => return Err(CommandError::usage(format!("未知作用域 {scope:?}。"))),
    })
}

fn parse_expected_fingerprint(input: &str) -> Result<FingerprintExpectation, CommandError> {
    if input == "none" {
        return Ok(FingerprintExpectation::Absent);
    }
    let hash = input.strip_prefix("sha256:").unwrap_or(input);
    if hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Ok(FingerprintExpectation::Sha256(hash.to_ascii_lowercase()));
    }
    Err(CommandError::usage(
        "指纹须为 64 位十六进制字符串（可带 sha256: 前缀）或 none。",
    ))
}

fn parse_args(command: Command, args: &[String]) -> Result<CommandArgs<'_>, CommandError> {
    let mut positionals = Vec::new();
    let mut scope = None;
    let mut approve = false;
    let mut expected = FingerprintExpectation::Any;
    let mut force_string = false;
    let mut json_value = None;
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        let mut flag_value = || {
            args.next()
                .filter(|value| !value.starts_with("--"))
                .ok_or_else(|| CommandError::usage(format!("{arg} 缺少参数。")))
        };
        match arg {
            "--json" => {}
            "--scope" => scope = Some(parse_scope(flag_value()?)?),
            "--approve" if command.is_write() => approve = true,
            "--expected-fingerprint" if command.is_write() => {
                expected = parse_expected_fingerprint(flag_value()?)?;
            }
            "--string" if matches!(command, Command::Set) => force_string = true,
            "--json-value" if matches!(command, Command::Set) => json_value = Some(flag_value()?),
            "--" => {
                positionals.extend(args);
                break;
            }
            _ if arg.starts_with("--")
                || (arg.starts_with('-')
                    && arg.len() > 1
                    && !arg.as_bytes()[1].is_ascii_digit()) =>
            {
                return Err(CommandError::usage(format!("未知选项 {arg:?}。")));
            }
            _ => positionals.push(arg),
        }
    }
    if force_string && json_value.is_some() {
        return Err(CommandError::usage(
            "--string 与 --json-value 不能同时使用。",
        ));
    }
    let operation = match (command, positionals.as_slice()) {
        (Command::Get, [key]) if !key.is_empty() => Operation::Get(key),
        (Command::Set, [key, ..])
            if !key.is_empty()
                && (positionals.len() == 2 || (positionals.len() == 1 && json_value.is_some())) =>
        {
            let value = if let Some(input) = json_value {
                kiana_json::parse(input).map_err(|error| {
                    CommandError::usage(format!("--json-value 的 JSON 无效：{error}"))
                })?
            } else {
                parse_positional_value(positionals[1], force_string)
            };
            Operation::Set(key, value)
        }
        (Command::Unset, [key]) if !key.is_empty() => Operation::Unset(key),
        (Command::Explain, [key]) if !key.is_empty() => Operation::Explain(key),
        (Command::Validate, []) => Operation::Validate,
        _ => return Err(CommandError::usage("位置参数的数量或内容无效。")),
    };
    if command.is_write()
        && let Some(scope) = scope
        && !matches!(
            scope,
            SettingsScope::Global | SettingsScope::Project | SettingsScope::Local
        )
    {
        return Err(CommandError::new(
            2,
            "read-only",
            format!("read-only：{} 作用域不支持写入。", scope.as_str()),
        ));
    }
    Ok(CommandArgs {
        operation,
        scope,
        approve,
        expected,
    })
}

fn parse_positional_value(input: &str, force_string: bool) -> Value {
    if !force_string
        && let Ok(value) = kiana_json::parse(input)
        && !value.is_string()
    {
        return value;
    }
    Value::String(input.to_owned())
}

pub fn handle_settings_subcommand(
    args: &[String],
    options: &PackageCommandRuntimeOptions,
) -> SettingsCommandOutcome {
    let [config, command, args @ ..] = args else {
        return SettingsCommandOutcome::NotHandled;
    };
    let command = match (config.as_str(), command.as_str()) {
        ("config", "get") => Command::Get,
        ("config", "set") => Command::Set,
        ("config", "unset") => Command::Unset,
        ("config", "explain") => Command::Explain,
        ("config", "validate") => Command::Validate,
        ("config", "schema") => Command::Schema,
        _ => return SettingsCommandOutcome::NotHandled,
    };
    let output = &options.output;
    let flags = || {
        args.iter()
            .map(String::as_str)
            .take_while(|arg| *arg != "--")
    };
    if flags().any(|arg| matches!(arg, "-h" | "--help")) {
        output.write_line_stdout(&command.usage());
        return SettingsCommandOutcome::Handled { exit_code: 0 };
    }
    let json_output = flags().any(|arg| arg == "--json");
    let result = if matches!(command, Command::Schema) {
        run_schema(args, options)
    } else {
        match parse_args(command, args) {
            Ok(args) => run_command(args, options, json_output),
            Err(error) => {
                if command.is_write() {
                    let entry = ConfigAuditEntry::new(
                        ACTOR_CLI,
                        AuditAction::Rejected,
                        Some(rejected_scope(args).to_owned()),
                        AuditResult::Rejected,
                    )
                    .with_detail(json!({ "reason": error.code }));
                    let _ = audit::append(Path::new(&options.agent_dir), &entry);
                }
                Err(error)
            }
        }
    };
    let exit_code = result.unwrap_or_else(|error| error.report(command, json_output, output));
    SettingsCommandOutcome::Handled { exit_code }
}

fn rejected_scope(args: &[String]) -> &str {
    let mut scope = SettingsScope::Global.as_str();
    for pair in args.windows(2).take_while(|pair| pair[0] != "--") {
        if pair[0] == "--scope" && !pair[1].starts_with("--") {
            let Ok(parsed) = parse_scope(&pair[1]) else {
                return &pair[1];
            };
            scope = parsed.as_str();
        }
    }
    scope
}

fn run_schema(
    args: &[String],
    options: &PackageCommandRuntimeOptions,
) -> Result<i32, CommandError> {
    let mut pretty = false;
    let mut destination = None;
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        match arg {
            "--json" => {}
            "--pretty" => pretty = true,
            "--out" if destination.is_some() => {
                return Err(CommandError::usage("--out 只能指定一次。"));
            }
            "--out" => {
                let path = args
                    .next()
                    .filter(|path| !path.starts_with("--"))
                    .ok_or_else(|| CommandError::usage("--out 缺少参数。"))?;
                destination = Some(Path::new(&options.cwd).join(path));
            }
            _ if arg.starts_with('-') => {
                return Err(CommandError::usage(format!("未知选项 {arg:?}。")));
            }
            _ => return Err(CommandError::usage(format!("无效位置参数 {arg:?}。"))),
        }
    }
    let schema = if pretty {
        settings_schema_json()
    } else {
        let sorted = kiana_json::sort_js_keys(&generate_settings_schema());
        format!("{}\n", kiana_json::stringify(&sorted))
    };
    if let Some(path) = destination {
        write_schema_atomic(&path, schema.as_bytes()).map_err(|error| {
            CommandError::new(1, "io", format!("无法写入设置 schema {path:?}：{error}"))
        })?;
    } else {
        options.output.write_stdout(&schema);
    }
    Ok(0)
}

fn write_schema_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|_| path.file_name().is_some())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "无效的输出文件路径"))?;
    let pid = std::process::id();
    let mut attempt = 0;
    let (temporary, mut file) = loop {
        let temporary = parent.join(format!(".kiana-schema-{pid}-{attempt}.tmp"));
        attempt += 1;
        if temporary == path {
            continue;
        }
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(file) => break (temporary, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    // 关闭临时文件后再重命名或清理，兼容不能重命名打开文件的平台。
    drop(file);
    let result = written.and_then(|()| fs::rename(&temporary, path));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn run_command(
    args: CommandArgs<'_>,
    options: &PackageCommandRuntimeOptions,
    json_output: bool,
) -> Result<i32, CommandError> {
    let project_trusted = args.approve
        || ProjectTrustStore::new(&options.agent_dir)
            .get(&options.cwd)
            .map_err(|error| {
                CommandError::new(1, "io", format!("无法读取项目信任记录：{error}"))
            })?
            == Some(true);
    let settings = SettingsManager::create_with_options(
        &options.cwd,
        &options.agent_dir,
        SettingsManagerCreateOptions {
            project_trusted: Some(project_trusted),
        },
    );
    let output = &options.output;
    let cwd = Path::new(&options.cwd);
    let paths = || {
        let storage = FileSettingsStorage::new(&options.cwd, &options.agent_dir);
        ConfigPaths {
            user_settings: storage.global_settings_path().into(),
            ..ConfigPaths::default()
        }
    };
    let scope = args.scope;
    let (result, exit_code) = match args.operation {
        Operation::Get(key) => {
            let info = get(&settings, key, scope);
            if !json_output {
                output.write_line_stdout(&display_value(&info["value"]));
            }
            (info, 0)
        }
        Operation::Set(key, value) => {
            let result = edit(&settings, scope, key, Some(value), &args.expected, output)?;
            if !json_output {
                print_edit(&result, false, output);
            }
            (result, 0)
        }
        Operation::Unset(key) => {
            let result = edit(&settings, scope, key, None, &args.expected, output)?;
            if !json_output {
                print_edit(&result, true, output);
            }
            (result, 0)
        }
        Operation::Explain(key) => {
            let result = explain(&settings, &paths(), cwd, key, scope)?;
            if !json_output {
                print_explanation(&result, output);
            }
            (result, 0)
        }
        Operation::Validate => {
            let result = validate(&settings, &paths(), cwd, scope);
            if !json_output {
                print_validation(&result, output);
            }
            let exit_code = i32::from(result["ok"] != true);
            (result, exit_code)
        }
    };
    if json_output {
        output.write_line_stdout(&kiana_json::stringify(&result));
    }
    Ok(exit_code)
}

fn edit(
    settings: &SettingsManager,
    scope: Option<SettingsScope>,
    key: &str,
    value: Option<Value>,
    expected: &FingerprintExpectation,
    output: &Output,
) -> Result<Value, CommandError> {
    let scope = scope.unwrap_or(SettingsScope::Global);
    let result = match &value {
        Some(value) => settings.set_value(scope, key, value.clone(), expected),
        None => settings.unset_value(scope, key, expected),
    }
    .map_err(|error| edit_error(error, expected))?;
    if let Some(warning) = result.audit_warning {
        output.write_line_stderr(&warning);
    }
    Ok(json!({
        "key": key,
        "value": value,
        "scope": scope.as_str(),
        "fingerprint": format_fingerprint(result.fingerprint.as_deref()),
        "modified": result.modified,
    }))
}

fn edit_error(error: SettingsValueError, expected: &FingerprintExpectation) -> CommandError {
    if let Some(actual) = error.conflict_actual_fingerprint() {
        let expected = match expected {
            FingerprintExpectation::Sha256(hash) => Some(hash.as_str()),
            FingerprintExpectation::Any | FingerprintExpectation::Absent => None,
        };
        return CommandError::new(3, "config_conflict", error.message())
            .with_detail("expected", json!(format_fingerprint(expected)))
            .with_detail("actual", json!(format_fingerprint(actual)));
    }
    let message = error.message();
    let code = match message.split_once('：').map(|(code, _)| code) {
        Some("unknown-field") => "unknown-field",
        Some("invalid-type") => "invalid-type",
        Some("invalid-value") => "invalid-value",
        Some("deprecated-key") => "deprecated-key",
        Some("read-only") => "read-only",
        _ if message.contains("read-only or not a regular file") => "read-only",
        _ if message == PROJECT_NOT_TRUSTED_WRITE_MESSAGE => "project-not-trusted",
        _ => "io",
    };
    CommandError::new(1, code, format!("修改设置失败：{message}"))
}

fn format_fingerprint(fingerprint: Option<&str>) -> Option<String> {
    fingerprint.map(|hash| format!("sha256:{hash}"))
}

fn display_value(value: &Value) -> String {
    value
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| kiana_json::stringify(value))
}

fn print_edit(result: &Value, unset: bool, output: &Output) {
    let key = display_value(&result["key"]);
    let scope = display_value(&result["scope"]);
    let change = match (unset, result["modified"] == true) {
        (true, true) => "已删除",
        (true, false) => "无此设置",
        (false, true) => "已设置",
        (false, false) => "设置值未变更",
    };
    output.write_line_stdout(&format!("{change} `{key}`（{scope}）。"));
}

fn print_explanation(result: &Value, output: &Output) {
    let key = display_value(&result["key"]);
    let value = display_value(&result["value"]);
    let kind = display_value(&result["type"]);
    let origin = result["origin"].as_str().unwrap_or("无");
    output.write_line_stdout(&format!(
        "`{key}` 的值为 {value}（类型 {kind}，来源 {origin}）。"
    ));
    if !result["allowed"].is_null() {
        output.write_line_stdout(&format!(
            "允许的值为 {}。",
            display_value(&result["allowed"])
        ));
    }
    if let Some(link) = result["docLink"].as_str() {
        output.write_line_stdout(&format!("设置文档 {link}"));
    }
}

const EXPLAIN_LAYERS: [(ConfigLayerSource, SettingsScope); 9] = [
    (ConfigLayerSource::Builtin, SettingsScope::Builtin),
    (ConfigLayerSource::System, SettingsScope::System),
    (ConfigLayerSource::Managed, SettingsScope::Managed),
    (ConfigLayerSource::Enterprise, SettingsScope::Enterprise),
    (ConfigLayerSource::User, SettingsScope::Global),
    (ConfigLayerSource::Project, SettingsScope::Project),
    (ConfigLayerSource::Local, SettingsScope::Local),
    (ConfigLayerSource::CliFlag, SettingsScope::CliFlag),
    (ConfigLayerSource::Session, SettingsScope::Session),
];

fn layer_visible(settings: &SettingsManager, scope: SettingsScope) -> bool {
    settings.is_project_trusted() || !matches!(scope, SettingsScope::Project | SettingsScope::Local)
}

fn read_key(settings: &SettingsManager, key: &str, scope: Option<SettingsScope>) -> KeyValueInfo {
    // 单层查询可以直接读文件，CLI 要先应用与合并查询相同的信任结论。
    if scope.is_some_and(|scope| !layer_visible(settings, scope)) {
        return KeyValueInfo {
            key: key.to_owned(),
            value: None,
            origin: None,
            scope,
            file: None,
            fingerprint: None,
        };
    }
    settings.get_key_info(key, scope)
}

fn get(settings: &SettingsManager, key: &str, scope: Option<SettingsScope>) -> Value {
    let info = read_key(settings, key, scope);
    json!({
        "key": info.key,
        "value": info.value,
        "origin": info.origin.map(ConfigLayerSource::as_str),
        "scope": info.scope.map(SettingsScope::as_str),
        "file": info.file.map(|path| path.to_string_lossy().into_owned()),
        "fingerprint": format_fingerprint(info.fingerprint.as_deref()),
    })
}

fn explain(
    settings: &SettingsManager,
    paths: &ConfigPaths,
    cwd: &Path,
    key: &str,
    scope: Option<SettingsScope>,
) -> Result<Value, CommandError> {
    let invalid_path = |suggestion: Option<&str>| {
        let mut message = format!("未知设置键 `{key}`。");
        if let Some(suggestion) = suggestion {
            message.push_str(&format!("建议使用 `{suggestion}`。"));
        } else {
            message.push_str("建议核对设置键的拼写。");
        }
        CommandError::new(1, "unknown-field", message).with_detail("suggestion", json!(suggestion))
    };
    let schema = generate_settings_schema();
    let path = split_settings_key_path(key).ok_or_else(|| invalid_path(None))?;
    let [root_key, rest @ ..] = path.as_slice() else {
        return Err(invalid_path(None));
    };
    let root = schema["properties"]
        .as_object()
        .expect("发布的设置架构声明了顶层字段");
    let root_field = root.get(root_key).ok_or_else(|| {
        invalid_path(suggest_nearest_key(
            root_key,
            root.keys().map(String::as_str),
        ))
    })?;
    let info = read_key(settings, key, scope);
    let field = explain_field(root_field, rest, info.value.is_some()).map_err(invalid_path)?;
    let (kind, allowed) = explain_type(field, info.value.as_ref());
    let layers: Vec<_> = EXPLAIN_LAYERS
        .iter()
        .map(|&(source, scope)| {
            let value = read_key(settings, key, Some(scope)).value;
            let file = source.standard_path_with(paths, cwd);
            json!({
                "source": source.as_str(),
                "hasValue": value.is_some(),
                "path": file.map(|path| path.to_string_lossy().into_owned()),
                "value": value,
            })
        })
        .collect();
    let doc_link = match root_key.as_str() {
        "permissions" => "docs/guide/permissions.md",
        "hooks" => "docs/guide/hooks.md",
        _ => "docs/guide/settings.md",
    };
    Ok(json!({
        "key": key,
        "type": kind,
        "allowed": allowed,
        "value": info.value,
        "origin": info.origin.map(ConfigLayerSource::as_str),
        "layers": layers,
        "fingerprint": format_fingerprint(info.fingerprint.as_deref()),
        "docLink": doc_link,
    }))
}

fn explain_field<'a>(
    schema: &'a Value,
    path: &[String],
    has_value: bool,
) -> Result<&'a Value, Option<&'a str>> {
    let [key, rest @ ..] = path else {
        return Ok(schema);
    };
    if let Some(branches) = schema["anyOf"].as_array() {
        let mut suggestion = None;
        for branch in branches {
            match explain_field(branch, path, has_value) {
                Ok(field) => return Ok(field),
                Err(candidate) => suggestion = suggestion.or(candidate),
            }
        }
        return Err(suggestion);
    }
    let child = schema["properties"]
        .get(key)
        .or_else(|| schema["patternProperties"].get("^.*$"))
        .or_else(|| {
            let additional = &schema["additionalProperties"];
            additional.is_object().then_some(additional)
        })
        .or_else(|| {
            let index = key.parse::<usize>().ok()?;
            (key == &index.to_string())
                .then(|| schema.get("items"))
                .flatten()
        });
    if let Some(child) = child {
        return explain_field(child, rest, has_value);
    }
    // 钩子名等开放字段由用户配置，已存在的键可根据实际值展示类型。
    if has_value
        && (schema["additionalProperties"] == true
            || (schema["type"] == "object" && schema["additionalProperties"].is_null())
            || schema.as_object().is_some_and(Map::is_empty))
    {
        return Ok(&Value::Null);
    }
    let suggestion = schema["properties"]
        .as_object()
        .and_then(|fields| suggest_nearest_key(key, fields.keys().map(String::as_str)));
    Err(suggestion)
}

fn explain_type<'a>(schema: &'a Value, value: Option<&Value>) -> (&'static str, Option<&'a Value>) {
    if let Some(allowed) = schema.get("enum") {
        return ("enum", Some(allowed));
    }
    let observed = match value {
        Some(Value::String(_)) => Some("string"),
        Some(Value::Bool(_)) => Some("boolean"),
        Some(Value::Number(_)) => Some("number"),
        Some(Value::Object(_)) => Some("object"),
        Some(Value::Array(_)) => Some("array"),
        _ => None,
    };
    if let Some(branches) = schema["anyOf"].as_array()
        && let Some(primary) = branches.first()
    {
        // 联合类型在有值时展示相应分支，未设置时使用声明的首个分支。
        let matching = branches.iter().find(|branch| {
            let (kind, _) = explain_type(branch, None);
            Some(kind) == observed || (kind == "enum" && branch["type"].as_str() == observed)
        });
        return explain_type(matching.unwrap_or(primary), value);
    }
    let declared = schema["type"].as_str().or_else(|| {
        let types = schema["type"].as_array()?;
        let mut types = types
            .iter()
            .filter_map(Value::as_str)
            .filter(|kind| *kind != "null");
        types
            .clone()
            .find(|&kind| Some(kind) == observed)
            .or_else(|| types.next())
    });
    let kind = match declared.or(observed) {
        Some("string") => "string",
        Some("boolean") => "boolean",
        Some("number" | "integer") => "number",
        Some("array") => "array",
        _ => "object",
    };
    (kind, None)
}

fn validate(
    settings: &SettingsManager,
    paths: &ConfigPaths,
    cwd: &Path,
    scope: Option<SettingsScope>,
) -> Value {
    let (layers, load_errors, fingerprint) =
        ConfigLayers::load_for_validation(cwd, paths, |source| {
            EXPLAIN_LAYERS.iter().any(|&(candidate, layer_scope)| {
                source == candidate
                    && scope.is_none_or(|scope| scope == layer_scope)
                    && layer_visible(settings, layer_scope)
            })
        });
    let file_scope = |file: &Path| {
        EXPLAIN_LAYERS
            .iter()
            .map(|&(source, _)| source)
            .find(|source| source.standard_path_with(paths, cwd).as_deref() == Some(file))
    };
    let mut diagnostics = Vec::new();
    match layers.resolve() {
        Ok(resolved) => diagnostics.extend(
            resolved
                .diagnostics()
                .iter()
                .map(|diagnostic| validation_diagnostic(diagnostic, file_scope(&diagnostic.file))),
        ),
        Err(error) => {
            // 无法合并时仍报告各成功解析层的字段诊断。
            for layer in layers.layers() {
                diagnostics.extend(
                    layer
                        .diagnostics
                        .iter()
                        .map(|diagnostic| validation_diagnostic(diagnostic, Some(layer.source))),
                );
            }
            if let ConfigLayersError::PolicyVersionTooNew {
                path,
                found,
                supported,
            } = error
            {
                diagnostics.push(json!({
                    "file": path.to_string_lossy(),
                    "scope": file_scope(&path).map(ConfigLayerSource::as_str),
                    "line": null,
                    "column": null,
                    "keyPath": "settingsVersion",
                    "severity": "error",
                    "code": "unsupported-version",
                    "message": format!("策略文件的设置版本为 {found}，本程序最高支持 {supported}。"),
                    "suggestion": "请使用支持该配置版本的 Kiana。",
                    "docLink": "docs/guide/settings.md",
                }));
            }
        }
    }
    for error in load_errors {
        match error {
            LayerLoadError::Parse(diagnostic) => {
                diagnostics.push(validation_diagnostic(
                    &diagnostic,
                    file_scope(&diagnostic.file),
                ));
            }
            LayerLoadError::Io { path, error } => {
                diagnostics.push(json!({
                    "file": path.to_string_lossy(),
                    "scope": file_scope(&path).map(ConfigLayerSource::as_str),
                    "line": null,
                    "column": null,
                    "keyPath": "",
                    "severity": "error",
                    "code": "io-error",
                    "message": format!("无法读取设置文件。系统错误为 {error}。"),
                    "suggestion": null,
                    "docLink": null,
                }));
            }
        }
    }
    json!({
        "ok": diagnostics.is_empty(),
        "diagnostics": diagnostics,
        "fingerprint": fingerprint,
    })
}

fn validation_diagnostic(diagnostic: &StrictDiagnostic, scope: Option<ConfigLayerSource>) -> Value {
    let position = diagnostic.range.map(|range| range.start);
    let severity = match diagnostic.severity {
        Severity::Warning => "warning",
        Severity::Error => "error",
    };
    let (message, suggestion) = validation_text(diagnostic);
    json!({
        "file": diagnostic.file.to_string_lossy(),
        "scope": scope.map(ConfigLayerSource::as_str),
        "line": position.map(|pos| pos.line),
        "column": position.map(|pos| pos.column),
        "keyPath": diagnostic.key_path,
        "severity": severity,
        "code": diagnostic.code,
        "message": message,
        "suggestion": suggestion,
        "docLink": diagnostic.doc_link,
    })
}

fn validation_text(diagnostic: &StrictDiagnostic) -> (String, Option<String>) {
    use StrictDiagnosticKind::{
        DeprecatedKey, InvalidType, InvalidValue, LayerRejected, ParseError, ProfileForbiddenKey,
        UnknownField, UnknownProfile,
    };

    let key = &diagnostic.key_path;
    let subject = if key.is_empty() {
        "设置文件根节点".to_owned()
    } else {
        format!("设置键 `{key}`")
    };
    let mut suggestion = diagnostic.suggestion.clone();
    let message = match diagnostic.kind {
        ParseError => {
            if suggestion.is_some() {
                suggestion = Some("检查逗号是否缺失或多余，并确认括号成对。".to_owned());
            }
            "JSON 语法无效。".to_owned()
        }
        UnknownField => format!("未知{subject}。"),
        DeprecatedKey => format!("{subject}已弃用。"),
        InvalidType => {
            if suggestion.is_some() {
                let tip = match key.as_str() {
                    "theme" => r#"使用 JSON 字符串填写主题名称，例如 "dark"。"#,
                    "permissions.allow" | "permissions.deny" | "permissions.ask" => {
                        r#"使用规则数组，例如 ["command:npm run build", "path:docs"]。"#
                    }
                    "permissions.addDirs"
                    | "permissions.workspaceRoots"
                    | "permissions.additionalDirectories" => {
                        r#"使用目录路径数组，例如 ["./src", "/tmp/workspace"]。"#
                    }
                    "hooks" => "使用以钩子事件名为键的 JSON 对象。",
                    "env" => "使用以环境变量名为键的 JSON 对象。",
                    "profiles" => "使用以配置档名称为键的 JSON 对象。",
                    path if path.starts_with("env.") => "使用字符串、数字或布尔值填写环境变量。",
                    path if path.starts_with("profiles.") => "使用 JSON 对象定义配置档。",
                    _ => "按设置架构要求填写 JSON 值。",
                };
                suggestion = Some(tip.to_owned());
            }
            if let Some((expected, received)) = diagnostic
                .message
                .strip_prefix("expected ")
                .and_then(|description| description.split_once(", but received "))
            {
                format!("{subject}的类型无效，期望 {expected}，实际为 {received}。")
            } else {
                format!("{subject}的 JSON 类型无效。")
            }
        }
        InvalidValue => {
            suggestion = suggestion.as_deref().map(|tip| {
                if let Some(allowed) = tip.strip_prefix("expected one of ") {
                    format!("从以下值中选择：{allowed}。")
                } else {
                    match key.split('.').next() {
                        Some("env") => "使用非空环境变量名，且名称中不含等号或 NUL。".to_owned(),
                        Some("profiles") => "使用 JSON 对象定义配置档。".to_owned(),
                        _ => "核对设置架构中的取值要求。".to_owned(),
                    }
                }
            });
            format!("{subject}的值不符合设置架构。")
        }
        LayerRejected => "策略层含有字段错误，已跳过该层的普通配置。".to_owned(),
        UnknownProfile => "所选配置档不存在。".to_owned(),
        ProfileForbiddenKey => format!("配置档中的{subject}为保留字段。"),
    };
    (message, suggestion)
}

fn print_validation(report: &Value, output: &Output) {
    if report["ok"] == true {
        output.write_line_stdout("设置验证通过。");
        return;
    }
    if let Some(diagnostics) = report["diagnostics"].as_array() {
        for diagnostic in diagnostics {
            let mut location = diagnostic["file"].as_str().unwrap_or_default().to_owned();
            if let (Some(line), Some(column)) =
                (diagnostic["line"].as_u64(), diagnostic["column"].as_u64())
            {
                location.push_str(&format!(":{line}:{column}"));
            }
            let severity = if diagnostic["severity"] == "error" {
                "错误"
            } else {
                "警告"
            };
            let code = diagnostic["code"].as_str().unwrap_or_default();
            let message = diagnostic["message"].as_str().unwrap_or_default();
            output.write_line_stderr(&format!("{location} [{severity} {code}] {message}"));
            if let Some(suggestion) = diagnostic["suggestion"].as_str() {
                output.write_line_stderr(&format!("建议 {suggestion}"));
            }
        }
    }
}
