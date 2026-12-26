//! 会话 writer lease 的持有者元数据与接手请求标记。
//!
//! 元数据文件只用于展示和判断旧进程是否存活，不参与互斥；真正的互斥仍由 sidecar
//! 锁与协调锁完成。接手请求由接手方写入，旧写者轮询到后协作降级。

use std::io;
use std::path::Path;
use std::time::Duration;

use kiana_core::file_lock::FileLock;
use serde_json::{Value, json};

use super::{coordination_path_for, lease_key, lock_path_for, owner_path_for, takeover_path_for};

/// 接手时等待旧写者释放的默认上限。
pub const DEFAULT_TAKEOVER_TIMEOUT: Duration = Duration::from_secs(5);

/// 当前写者的元数据；只用于展示与判断旧进程是否还在，不参与锁互斥。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionLeaseOwner {
    pub pid: u32,
    pub process_start_token: Option<String>,
    pub session_id: Option<String>,
    pub acquired_at: String,
}

impl SessionLeaseOwner {
    /// 当前进程的持有者描述。
    pub fn current(session_id: Option<&str>) -> Self {
        Self {
            pid: std::process::id(),
            process_start_token: current_process_start_token(),
            session_id: session_id.map(str::to_string),
            acquired_at: now_iso_string(),
        }
    }

    /// 锁被占用但读不到元数据（旧版本或元数据刚被删除）时的占位。
    pub fn unknown() -> Self {
        Self {
            pid: 0,
            process_start_token: None,
            session_id: None,
            acquired_at: String::new(),
        }
    }

    /// 进程是否仍存活；缺失启动 token 时只按 PID 判断，不误清活进程。
    pub fn is_alive(&self) -> bool {
        process_is_alive(self.pid, self.process_start_token.as_deref())
    }

    pub(super) fn to_json(&self) -> Value {
        json!({
            "pid": self.pid,
            "processStartToken": self.process_start_token,
            "sessionId": self.session_id,
            "acquiredAt": self.acquired_at,
        })
    }

    fn from_json(value: &Value) -> Option<Self> {
        let pid = value.get("pid")?.as_u64()?;
        let pid = u32::try_from(pid).ok()?;
        let token = value.get("processStartToken").and_then(value_to_token);
        let session_id = value
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_string);
        let acquired_at = value
            .get("acquiredAt")
            .or_else(|| value.get("requestedAt"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        Some(Self {
            pid,
            process_start_token: token,
            session_id,
            acquired_at,
        })
    }
}

/// 接手请求标记；由接手方写入，旧写者检查到后协作降级。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TakeoverRequest {
    pub pid: u32,
    pub process_start_token: Option<String>,
    pub session_id: Option<String>,
    pub requested_at: String,
}

impl TakeoverRequest {
    pub fn current(session_id: Option<&str>) -> Self {
        Self {
            pid: std::process::id(),
            process_start_token: current_process_start_token(),
            session_id: session_id.map(str::to_string),
            requested_at: now_iso_string(),
        }
    }

    pub fn is_alive(&self) -> bool {
        process_is_alive(self.pid, self.process_start_token.as_deref())
    }

    fn to_json(&self) -> Value {
        json!({
            "pid": self.pid,
            "processStartToken": self.process_start_token,
            "sessionId": self.session_id,
            "requestedAt": self.requested_at,
        })
    }

    fn from_json(value: &Value) -> Option<Self> {
        let pid = u32::try_from(value.get("pid")?.as_u64()?).ok()?;
        Some(Self {
            pid,
            process_start_token: value.get("processStartToken").and_then(value_to_token),
            session_id: value
                .get("sessionId")
                .and_then(Value::as_str)
                .map(str::to_string),
            requested_at: value
                .get("requestedAt")
                .or_else(|| value.get("acquiredAt"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        })
    }
}

/// 当前是否被占用，并尽量返回持有者元数据；锁空闲时清理遗留元数据。
pub fn is_busy_with_owner(session_file: &Path) -> Option<SessionLeaseOwner> {
    let key = lease_key(session_file);
    let lock_path = lock_path_for(&key);
    let owner_path = owner_path_for(&key);
    let coordination_path = coordination_path_for(&key);
    let Ok(_coordination) =
        FileLock::acquire_with_timeout(&coordination_path, Duration::from_millis(250))
    else {
        if !lock_path.exists() {
            return None;
        }
        return Some(read_owner_path(&owner_path).unwrap_or_else(SessionLeaseOwner::unknown));
    };
    if !lock_path.exists() {
        let _ = std::fs::remove_file(&owner_path);
        return None;
    }
    match FileLock::try_acquire_exclusive(&lock_path) {
        Ok(Some(file)) => {
            // 锁文件存在但无人持有：崩溃遗留，协调锁下可以安全清理。
            drop(file);
            let _ = std::fs::remove_file(&lock_path);
            let _ = std::fs::remove_file(&owner_path);
            None
        }
        Ok(None) => Some(read_owner_path(&owner_path).unwrap_or_else(SessionLeaseOwner::unknown)),
        Err(_) => Some(read_owner_path(&owner_path).unwrap_or_else(SessionLeaseOwner::unknown)),
    }
}

/// 读取会话文件的持有者元数据（不判断锁是否仍被持有）。
pub fn read_owner(session_file: &Path) -> Option<SessionLeaseOwner> {
    read_owner_path(&owner_path_for(&lease_key(session_file)))
}

/// 是否有存活的接手请求；死进程留下的标记会被清理。
pub fn takeover_requested(session_file: &Path) -> bool {
    takeover_requested_path(&lease_key(session_file))
}

fn current_process_start_token() -> Option<String> {
    kiana_core::process::process_start_time(std::process::id()).map(|time| time.to_string())
}

fn process_is_alive(pid: u32, expected_token: Option<&str>) -> bool {
    if pid == 0 || pid == u32::MAX || !kiana_core::process::pid_exists(pid) {
        return false;
    }
    match expected_token {
        // 缺失 token 只当未知，不能据此清掉活 PID。
        None => true,
        Some(expected) => match kiana_core::process::process_start_time(pid) {
            Some(actual) => actual.to_string() == expected,
            None => true,
        },
    }
}

fn value_to_token(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

fn now_iso_string() -> String {
    kiana_ai::model_catalog::js_date_to_iso_string(kiana_ai::model_catalog::now_epoch_millis())
}

fn read_bounded_json(path: &Path) -> Option<Value> {
    let metadata = std::fs::symlink_metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > 4096 {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let text = String::from_utf8(bytes).ok()?;
    kiana_json::parse(&text).ok()
}

pub(super) fn read_owner_path(path: &Path) -> Option<SessionLeaseOwner> {
    SessionLeaseOwner::from_json(&read_bounded_json(path)?)
}

fn read_takeover_request_path(path: &Path) -> Option<TakeoverRequest> {
    let request = TakeoverRequest::from_json(&read_bounded_json(path)?)?;
    if !request.is_alive() {
        let _ = std::fs::remove_file(path);
        return None;
    }
    Some(request)
}

pub(super) fn takeover_requested_path(key: &Path) -> bool {
    read_takeover_request_path(&takeover_path_for(key)).is_some()
}

pub(super) fn write_private_json(path: &Path, value: &Value) -> io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let name = path.file_name().unwrap_or_default();
    let mut temp_name = std::ffi::OsString::from(".");
    temp_name.push(name);
    temp_name.push(format!(".tmp.{}", uuid::Uuid::new_v4().simple()));
    let temp_path = parent.join(temp_name);
    let text = kiana_json::stringify(value);
    let result = (|| -> io::Result<()> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temp_path)?;
        use std::io::Write;
        file.write_all(text.as_bytes())?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp_path, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp_path);
    }
    result
}

pub(super) fn write_takeover_request(key: &Path, request: &TakeoverRequest) -> io::Result<()> {
    write_private_json(&takeover_path_for(key), &request.to_json())
}

pub(super) fn clear_takeover_if_owned(key: &Path, request: &TakeoverRequest) {
    let path = takeover_path_for(key);
    if let Some(current) = read_takeover_request_path(&path)
        && current.pid == request.pid
        && current.process_start_token == request.process_start_token
    {
        let _ = std::fs::remove_file(path);
    }
}
