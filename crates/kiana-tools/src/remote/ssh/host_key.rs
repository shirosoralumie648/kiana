use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

use tokio::process::Command;

use crate::remote::ssh_diagnostics::{SshOperation, ssh_keygen_message, ssh_operation_message};

use super::arguments::check_field;
use super::error::{node_fs_error, node_fs_error_pair, node_read_file_error};
use super::process::{RunSshOptions, read_all, run_ssh};
use super::{
    HostKeyChangedError, SshFailure, SshTarget, is_js_space, js_trim, js_whitespace_fields, lock,
    ssh_arguments_with,
};

pub(super) fn host_key_scan_arguments(
    target: &SshTarget,
    scanned_text: &str,
) -> Result<Vec<String>, SshFailure> {
    let mut args = vec![
        "-N".to_owned(),
        "-o".to_owned(),
        "PreferredAuthentications=none".to_owned(),
    ];
    args.extend(ssh_arguments_with(target, false, scanned_text)?);
    Ok(args)
}

/// `mkdtemp(join(tmpdir(), prefix))`：`prefix` + 6 个随机字母数字。
///
/// 目录以 0700 创建（Unix），因为它会短暂存放 known-hosts 副本；随机后缀来自 `getrandom`。
fn mkdtemp(prefix: &str) -> Result<PathBuf, SshFailure> {
    mkdtemp_in(&std::env::temp_dir(), prefix)
}

/// `mkdtemp(join(base, prefix))`；错误消息是 Node 的 `<CODE>: <描述>, mkdtemp '<path>'`，
/// 路径带尝试过的随机后缀（libuv 的 `mkdtemp` 也这样报）。
///
/// 与 libuv 一致：EEXIST 时换一个随机名重试，共 10 次；最后一次仍冲突则报 EEXIST，路径用最后
/// 一次尝试的名字。其它错误立即按 Node 的 fs 消息返回。
pub(super) fn mkdtemp_in(base: &Path, prefix: &str) -> Result<PathBuf, SshFailure> {
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    // libuv 在 EEXIST 时换一个随机名重试 10 次，之后返回 EEXIST。
    let mut last = base.join(prefix);
    for _ in 0..10 {
        let mut bytes = [0u8; 6];
        getrandom::fill(&mut bytes).expect("the operating system provides random bytes");
        let suffix: String = bytes
            .iter()
            .map(|byte| ALPHABET[*byte as usize % ALPHABET.len()] as char)
            .collect();
        let path = base.join(format!("{prefix}{suffix}"));
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                last = path;
            }
            Err(error) => {
                return Err(node_fs_error(&error, "mkdtemp", &path.to_string_lossy()));
            }
        }
    }
    Err(SshFailure::Other(format!(
        "EEXIST: file already exists, mkdtemp '{}'",
        last.to_string_lossy()
    )))
}

/// 用 `accept-new` 对临时 known-hosts 文件连一次，抓取主机出示的 key（经由真实连接的同一路径：
/// `~/.ssh/config`、跳板机）。返回它的 known-hosts 行与指纹。
///
/// 返回 `(known-hosts 行, ssh-keygen -lf 的指纹行)`：两者都只丢弃 trim 后为空的行，内容本身
/// 不改写。探测失败的分类很关键：`SshError` 与 `HostKeyUnknownError` 被忽略（登录认证失败时
/// key 已在认证前写入临时文件），`HostKeyChangedError` 与其它错误原样上抛；抓不到任何行、读
/// 临时文件失败或启动 `ssh-keygen` 失败时另行报错。临时目录在返回前删除，删除失败
/// 被忽略。指纹只是展示材料，TS 注释明确说明它不等于认证，是否信任应由所有者核对后决定。
///
/// TS: packages/env/src/ssh.ts#scanHostKey
#[expect(
    clippy::disallowed_methods,
    reason = "ssh-keyscan 子进程需保留参数与输出解析语义"
)]
pub async fn scan_host_key(target: &SshTarget) -> Result<(Vec<String>, Vec<String>), SshFailure> {
    let directory = mkdtemp("kiana-env-hostkey-")?;
    let result = async {
        let scanned = directory.join("known_hosts");
        let scanned_text = scanned.to_string_lossy().into_owned();
        // Authentication may fail without the key; the key is recorded before authentication.
        let args = host_key_scan_arguments(target, &scanned_text)?;
        let attempt = run_ssh(
            target,
            "",
            RunSshOptions {
                args: Some(args),
                operation: SshOperation::ScanHostKey,
                ..RunSshOptions::default()
            },
        )
        .await;
        let ssh_error = match attempt {
            Ok(_) => None,
            Err(error @ (SshFailure::Ssh(_) | SshFailure::HostKeyUnknown(_))) => Some(error),
            Err(other) => return Err(other),
        };
        let lines = if scanned.exists() {
            let bytes = tokio::fs::read(&scanned)
                .await
                .map_err(|error| node_read_file_error(&error, &scanned_text))?;
            String::from_utf8_lossy(&bytes)
                .split('\n')
                .filter(|line| !js_trim(line).is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        if lines.is_empty() {
            return Err(ssh_error.unwrap_or_else(|| {
                SshFailure::Other(ssh_operation_message(
                    target,
                    SshOperation::ScanHostKey,
                    "SSH did not receive a host key from the remote service.",
                ))
            }));
        }
        let mut child = Command::new("ssh-keygen")
            .arg("-lf")
            .arg(&scanned)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| SshFailure::Other(ssh_keygen_message(target, &error)))?;
        let stdout = child.stdout.take().expect("stdout is piped");
        let stderr = child.stderr.take().expect("stderr is piped");
        let output = Arc::new(Mutex::new(Vec::new()));
        let output_task = tokio::spawn(read_all(stdout, Arc::clone(&output)));
        let stderr_task = tokio::spawn(read_all(stderr, Arc::new(Mutex::new(Vec::new()))));
        // The exit status is not checked: a non-zero `ssh-keygen` still resolves (possibly empty).
        let _ = child.wait().await;
        let _ = output_task.await;
        let _ = stderr_task.await;
        let fingerprints = String::from_utf8_lossy(&lock(&output))
            .split('\n')
            .filter(|line| !js_trim(line).is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>();
        Ok((lines, fingerprints))
    }
    .await;
    let _ = std::fs::remove_dir_all(&directory);
    result
}

/// `alias type key [comment]` 的一行 known-hosts：没有 marker、模式或哈希主机名。
///
/// 第一个字段必须逐字等于 `alias`，类型与 key 必须通过 [`valid_key_type`] /
/// [`valid_key_base64`]；因此 `@cert-authority` 这类以 marker 开头的行会因为第一个字段不是
/// 别名而被拒绝。返回 `(key_type, key)`，注释字段被忽略。
pub(super) fn parse_host_key_line(alias: &str, line: &str) -> Result<(String, String), SshFailure> {
    if line
        .chars()
        .any(|ch| matches!(ch, '\u{2028}' | '\u{2029}') || (ch.is_ascii_control() && ch != '\t'))
    {
        return Err(invalid_host_key_line());
    }
    let fields = js_whitespace_fields(line);
    match (fields.first(), fields.get(1), fields.get(2)) {
        (Some(host), Some(key_type), Some(key))
            if *host == alias && valid_key_type(key_type) && valid_key_base64(key) =>
        {
            Ok(((*key_type).to_owned(), (*key).to_owned()))
        }
        _ => Err(invalid_host_key_line()),
    }
}

fn invalid_host_key_line() -> SshFailure {
    SshFailure::Other(
        "The host key entry is invalid for the configured alias.\nWhile checking a known-hosts entry.\nCheck the entry's fingerprint with `ssh-keygen -lf` and the path to the known-hosts file.".to_owned(),
    )
}

/// known-hosts 的 key 类型：`ssh-*` / `ecdsa-sha2-*` 的后缀只允许小写字母、数字与 `-`，
/// `sk-*` 额外允许 `@` 与 `.`；其余前缀一律拒绝。
fn valid_key_type(text: &str) -> bool {
    let suffix_ok = |suffix: &str| {
        !suffix.is_empty()
            && suffix.chars().all(|character| {
                character.is_ascii_lowercase() || character.is_ascii_digit() || character == '-'
            })
    };
    if let Some(rest) = text.strip_prefix("ssh-") {
        return suffix_ok(rest);
    }
    if let Some(rest) = text.strip_prefix("ecdsa-sha2-") {
        return suffix_ok(rest);
    }
    if let Some(rest) = text.strip_prefix("sk-") {
        return !rest.is_empty()
            && rest.chars().all(|character| {
                character.is_ascii_lowercase()
                    || character.is_ascii_digit()
                    || matches!(character, '@' | '.' | '-')
            });
    }
    false
}

/// key 主体：只接受 base64 字母表（字母、数字、`+`、`/`）与末尾最多两个 `=`；
/// 三个及以上填充、空串都拒绝。
fn valid_key_base64(text: &str) -> bool {
    let mut base = text;
    for _ in 0..2 {
        if let Some(stripped) = base.strip_suffix('=') {
            base = stripped;
        }
    }
    !base.is_empty()
        && base.chars().all(|character| {
            character.is_ascii_alphanumeric() || character == '+' || character == '/'
        })
}

/// 正在被修改的 known-hosts 文件，同一个文件的修改串行进行。
///
/// 每个路径对应一把异步互斥锁；调用者在锁内完成「读 → 改 → 临时文件 → rename」，因此同一
/// 文件的并发修改不会互相覆盖，不同路径可以并行。这是进程内状态（对应 TS 的模块级 Map）；
/// 跨进程写同一个文件没有额外加锁，只依赖同目录 rename 的替换语义（临时文件与目标在同目录）。
static KNOWN_HOSTS_CHANGES: LazyLock<Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// 一次一个地、原子地重写 known-hosts 文件。
///
/// 先按路径取（或创建）串行锁，持锁执行 [`change_known_hosts_locked`]；结束后若表项还指向
/// 同一把锁且没有其它持有者（map 自己与本地 `serial` 各一份引用），就把表项移除，避免表无限
/// 增长。`change` 返回的错误会原样传出，且不会修改文件。
pub(super) async fn change_known_hosts<F>(file: &str, change: F) -> Result<(), SshFailure>
where
    F: FnOnce(Vec<String>) -> Result<Vec<String>, SshFailure>,
{
    let key = PathBuf::from(file);
    let serial = {
        let mut changes = lock(&KNOWN_HOSTS_CHANGES);
        Arc::clone(
            changes
                .entry(key.clone())
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))),
        )
    };
    let _guard = serial.lock().await;
    let result = change_known_hosts_locked(file, change).await;
    {
        let mut changes = lock(&KNOWN_HOSTS_CHANGES);
        // 只有在没有别的调用者还持有这个 mutex 时才把表项删掉（map 里一份 + 本地的 `serial`）。
        // 还有排队者时删掉，后面来的调用会新建一把锁，与排队者并发重写同一个文件。
        if changes
            .get(&key)
            .is_some_and(|entry| Arc::ptr_eq(entry, &serial) && Arc::strong_count(entry) == 2)
        {
            changes.remove(&key);
        }
    }
    result
}

/// 在串行锁内执行一次「读现有行 → `change` → 原子重写」。
///
/// 读取时按 `\n` 切分并丢掉空行（行内空白保留）；写出的内容若非空，每行以 `\n` 结尾。
/// 文件不存在时把空 Vec 交给 `change`。目录按 `mkdir -p` 语义以 0700 创建。只有 `rename` 失败
/// 时会删除临时文件，此时目标文件保持旧内容；`write_temp` 的 open/write_all/flush 任一失败则
/// 直接返回，已创建的 `<file>.<hex>.tmp` 不会被清理，可能残留临时文件。
async fn change_known_hosts_locked<F>(file: &str, change: F) -> Result<(), SshFailure>
where
    F: FnOnce(Vec<String>) -> Result<Vec<String>, SshFailure>,
{
    let path = Path::new(file);
    // `dirname("known_hosts")` is `"."`; only create a directory when there is one.
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        make_directory(parent)?;
    }
    let existing = if path.exists() {
        let bytes = tokio::fs::read(path)
            .await
            .map_err(|error| node_read_file_error(&error, file))?;
        String::from_utf8_lossy(&bytes)
            .split('\n')
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let lines = change(existing)?;
    // 临时文件与目标同目录（rename 不跨文件系统），名字带 6 字节随机十六进制，避免与残留的
    // 旧临时文件撞名。
    let temporary = format!("{file}.{}.tmp", random_hex(6));
    let content = if lines.is_empty() {
        String::new()
    } else {
        format!("{}\n", lines.join("\n"))
    };
    write_temp(&temporary, content.as_bytes())
        .await
        .map_err(|error| node_fs_error(&error, "open", &temporary))?;
    match tokio::fs::rename(&temporary, path).await {
        Ok(()) => Ok(()),
        Err(error) => {
            let _ = tokio::fs::remove_file(&temporary).await;
            Err(node_fs_error_pair(&error, "rename", &temporary, file))
        }
    }
}

/// `mkdir(path, { recursive: true, mode: 0o700 })`。
///
/// 与 Node 的递归实现一致：先 `mkdir` 完整路径；`ENOENT` 时先建父目录再重试；`EEXIST` 时只有
/// 路径是目录才算成功（否则原样报 EEXIST）。错误消息带**失败的那一级**路径（Node 的
/// `mkdir '/ro/a'`，不是完整路径）。
pub(super) fn make_directory(path: &Path) -> Result<(), SshFailure> {
    match create_directory(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            if path.is_dir() {
                Ok(())
            } else {
                Err(node_fs_error(&error, "mkdir", &path.to_string_lossy()))
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            // Node 的 `dirname` 对单段路径返回 "."。
            let parent = match path.parent() {
                Some(parent) if !parent.as_os_str().is_empty() => parent,
                _ => Path::new("."),
            };
            make_directory(parent)?;
            match create_directory(path) {
                Ok(()) => Ok(()),
                Err(error)
                    if error.kind() == std::io::ErrorKind::AlreadyExists && path.is_dir() =>
                {
                    Ok(())
                }
                Err(error) => Err(node_fs_error(&error, "mkdir", &path.to_string_lossy())),
            }
        }
        Err(error) => Err(node_fs_error(&error, "mkdir", &path.to_string_lossy())),
    }
}

fn create_directory(path: &Path) -> std::io::Result<()> {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

/// `writeFile(temporary, …, { mode: 0o600, flag: "wx" })`。
///
/// `create_new(true)` 对应 Node 的 `wx`：目标已存在时返回 EEXIST，不会截断别人正在写的文件；
/// Unix 上以 0600 创建。内容写完并 flush 后返回。
async fn write_temp(path: &str, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.flush()
}

/// 随机字节的十六进制串（`randomBytes(bytes).toString("hex")`），用于临时文件名；
/// 随机源失败会 panic（`expect`）。
fn random_hex(bytes: usize) -> String {
    let mut buffer = vec![0u8; bytes];
    getrandom::fill(&mut buffer).expect("the operating system provides random bytes");
    hex::encode(buffer)
}

/// 信任 `scan_host_key` 的 host-key 行：把它们加到目标的 known-hosts 文件里。只接受目标的别名下
/// 的普通行。与已信任的同类型 key 不同时以 [`HostKeyChangedError`] 拒绝；先 `forget_host_key` 才能
/// 换 key。
///
/// 流程：先在锁外把所有输入行逐行校验（任一行不合法就整体拒绝，不碰文件），再在文件锁内收集
/// 已有的 `(别名, 类型) -> key`：同类型同 key 跳过，同类型不同 key 返回
/// [`HostKeyChangedError`]，新类型追加到文件末尾。写入是「临时文件 + rename」，被拒时目标文件
/// 保持原样。
///
/// TS: packages/env/src/ssh.ts#acceptHostKey
pub async fn accept_host_key(target: &SshTarget, lines: &[String]) -> Result<(), SshFailure> {
    check_field("host key alias", &target.host_key_alias)?;
    let alias = target.host_key_alias.clone();
    let mut accepted: Vec<(String, String, String)> = Vec::with_capacity(lines.len());
    for line in lines {
        let (key_type, key) = parse_host_key_line(&alias, line)?;
        accepted.push((format!("{alias} {key_type} {key}"), key_type, key));
    }
    let changed_message = ssh_operation_message(
        target,
        SshOperation::ScanHostKey,
        "The SSH host key changed. Verify its fingerprint with the server administrator before replacing the trusted key.",
    );
    change_known_hosts(&target.known_hosts_file, move |existing| {
        let mut trusted: HashMap<String, String> = HashMap::new();
        for line in &existing {
            let fields = js_whitespace_fields(line);
            if let (Some(found_host), Some(key_type), Some(key)) =
                (fields.first(), fields.get(1), fields.get(2))
                && *found_host == alias
            {
                trusted.insert((*key_type).to_owned(), (*key).to_owned());
            }
        }
        let mut added: Vec<String> = Vec::new();
        for (line, key_type, key) in &accepted {
            let known = trusted.get(key_type);
            if known == Some(key) {
                continue;
            }
            if known.is_some() {
                return Err(SshFailure::HostKeyChanged(HostKeyChangedError {
                    message: changed_message,
                }));
            }
            trusted.insert(key_type.clone(), key.clone());
            added.push(line.clone());
        }
        let mut lines = existing;
        lines.extend(added);
        Ok(lines)
    })
    .await
}

/// 不再信任目标的别名下存的所有 key（例如所有者确认 host key 变更之后）。
///
/// 判断只看每行第一个 JS 空白分隔的字段：等于 `host_key_alias` 的行全部删除，其它行逐字保留
/// （含行内多余空白）。以 marker 开头的行（如 `@cert-authority ...`）第一个字段不是别名，
/// 因此不会被删除。重写同样串行且原子。
///
/// TS: packages/env/src/ssh.ts#forgetHostKey
pub async fn forget_host_key(target: &SshTarget) -> Result<(), SshFailure> {
    check_field("host key alias", &target.host_key_alias)?;
    let alias = target.host_key_alias.clone();
    change_known_hosts(&target.known_hosts_file, move |existing| {
        Ok(existing
            .into_iter()
            .filter(|line| {
                // JS: `line.trim().split(/\s+/)[0] !== target.hostKeyAlias`。
                js_trim(line)
                    .split(is_js_space)
                    .next()
                    .filter(|field| !field.is_empty())
                    != Some(alias.as_str())
            })
            .collect())
    })
    .await
}
