//! 常驻终端的状态文件：`~/.kiana/agent/terminals/<name>.json`。
//! 只给 `--list` 和重开提示看，不走任何协议；每次写都是原子替换。
use super::*;
use serde_json::json;

const VERSION: u64 = 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Meta {
    pub name: String,
    pub project: String,
    pub cwd: String,
    pub broker_pid: u32,
    pub child_pid: u32,
    pub started_at: u64,
    pub last_activity: u64,
    pub attached: bool,
    pub offline: bool,
    pub work: bool,
    pub status: String,
    pub minutes: u64,
    pub title: String,
}

pub(super) fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl Meta {
    fn to_value(&self) -> serde_json::Value {
        json!({
            "version": VERSION,
            "name": self.name,
            "project": self.project,
            "cwd": self.cwd,
            "broker_pid": self.broker_pid,
            "child_pid": self.child_pid,
            "started_at": self.started_at,
            "last_activity": self.last_activity,
            "attached": self.attached,
            "offline": self.offline,
            "work": self.work,
            "status": self.status,
            "minutes": self.minutes,
            "title": self.title,
        })
    }

    fn from_value(value: &serde_json::Value) -> Option<Self> {
        if value.get("version")?.as_u64()? != VERSION {
            return None;
        }
        let text = |key: &str| {
            value
                .get(key)
                .and_then(|field| field.as_str())
                .unwrap_or_default()
                .to_owned()
        };
        let number = |key: &str| value.get(key).and_then(|field| field.as_u64()).unwrap_or(0);
        let flag = |key: &str| {
            value
                .get(key)
                .and_then(|field| field.as_bool())
                .unwrap_or(false)
        };
        Some(Self {
            name: value.get("name")?.as_str()?.to_owned(),
            project: text("project"),
            cwd: text("cwd"),
            broker_pid: u32::try_from(number("broker_pid")).ok()?,
            child_pid: u32::try_from(number("child_pid")).ok()?,
            started_at: number("started_at"),
            last_activity: number("last_activity"),
            attached: flag("attached"),
            offline: flag("offline"),
            work: flag("work"),
            status: value
                .get("status")
                .and_then(|field| field.as_str())
                .unwrap_or("idle")
                .to_owned(),
            minutes: number("minutes"),
            title: text("title"),
        })
    }
}

/// 版本策略：当前只有 v1。读到更高版本按「没有状态」处理，不猜字段、不覆盖；
/// 以后升版本时在这里加 v1→v2 的迁移分支。
pub(super) fn read(path: &Path) -> Option<Meta> {
    let mut file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
        Err(error) => {
            crate::logging::stderr_line(format_args!("终端状态读取失败：{error}"));
            return None;
        }
    };
    let stat = match file.metadata() {
        Ok(stat) => stat,
        Err(error) => {
            crate::logging::stderr_line(format_args!("终端状态读取失败：{error}"));
            return None;
        }
    };
    if !stat.is_file() || stat.uid() != geteuid().as_raw() || stat.mode() & 0o077 != 0 {
        crate::logging::stderr_line(format_args!(
            "终端状态文件不安全，已忽略：{}",
            path.display()
        ));
        return None;
    }
    let mut text = String::new();
    if let Err(error) = file.read_to_string(&mut text) {
        crate::logging::stderr_line(format_args!("终端状态读取失败：{error}"));
        return None;
    }
    let value = match kiana_json::parse_native(&text) {
        Ok(value) => value,
        Err(error) => {
            crate::logging::stderr_line(format_args!("终端状态文件损坏：{error}"));
            return None;
        }
    };
    let parsed = Meta::from_value(&value);
    if parsed.is_none() {
        crate::logging::stderr_line(format_args!("终端状态文件版本或格式不支持。"));
    }
    parsed
}

/// 对状态文件做一次串行的读改写。所有写者（broker 和 TUI）都走这里，
/// 用 `<name>.json.lock` 互斥，避免互相覆盖字段。
pub(super) fn update(path: &Path, change: impl FnOnce(&mut Meta) -> bool) -> io::Result<()> {
    let lock_path = path.with_extension("json.lock");
    let lock = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&lock_path)?;
    let start = std::time::Instant::now();
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(std::fs::TryLockError::WouldBlock) if start.elapsed() < Duration::from_secs(2) => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(io::Error::other("等待终端状态锁超时。"));
            }
            Err(std::fs::TryLockError::Error(error)) => return Err(error),
        }
    }
    let mut info = read(path)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "终端状态文件还没写好。"))?;
    let result = if change(&mut info) {
        write(path, &info)
    } else {
        Ok(())
    };
    drop(lock);
    result
}

pub(super) fn write(path: &Path, meta: &Meta) -> io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("终端状态文件路径无效。"))?;
    let tmp = dir.join(format!(".meta.{}.tmp", std::process::id()));
    if let Err(error) = fs::remove_file(&tmp)
        && error.kind() != io::ErrorKind::NotFound
    {
        crate::logging::stderr_line(format_args!("清理终端状态临时文件失败：{error}"));
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&tmp)?;
    let written = (|| -> io::Result<()> {
        file.write_all(kiana_json::stringify_native(&meta.to_value()).as_bytes())?;
        file.sync_all()
    })();
    drop(file);
    if let Err(error) = written {
        if let Err(cleanup) = fs::remove_file(&tmp) {
            crate::logging::stderr_line(format_args!("清理终端状态临时文件失败：{cleanup}"));
        }
        return Err(error);
    }
    if let Err(error) = fs::rename(&tmp, path) {
        if let Err(cleanup) = fs::remove_file(&tmp) {
            crate::logging::stderr_line(format_args!("清理终端状态临时文件失败：{cleanup}"));
        }
        return Err(error);
    }
    // 目录项也刷盘，断电后 rename 不会丢；平台不支持目录 fsync 时只记录。
    match fs::File::open(dir).and_then(|file| file.sync_all()) {
        Ok(()) => {}
        Err(error)
            if matches!(
                error.raw_os_error(),
                Some(libc::EINVAL) | Some(libc::ENOTSUP) | Some(libc::EBADF)
            ) =>
        {
            crate::logging::stderr_line(format_args!("终端状态目录刷盘不受支持：{error}"));
        }
        Err(error) => return Err(error),
    }
    Ok(())
}

pub(super) fn remove(path: &Path) {
    if let Err(error) = fs::remove_file(path)
        && error.kind() != io::ErrorKind::NotFound
    {
        crate::logging::stderr_line(format_args!("删除终端状态文件失败：{error}"));
    }
}

/// 删除 `<name>.json.lock`。只在持有 `<name>.lock` 租约时调用（serve 退出、清理残留）。
pub(super) fn remove_lock(path: &Path) {
    if let Err(error) = fs::remove_file(path.with_extension("json.lock"))
        && error.kind() != io::ErrorKind::NotFound
    {
        crate::logging::stderr_line(format_args!("删除终端状态锁文件失败：{error}"));
    }
}

pub(super) fn status_label(status: &str) -> &'static str {
    match status {
        "starting" => "正在启动",
        "working" => "在做",
        "waiting" => "等你确认",
        "done" => "做完了",
        "draft" => "有草稿",
        _ => "空闲",
    }
}

pub(super) fn age_text(seconds: u64) -> String {
    if seconds < 60 {
        format!("{seconds} 秒")
    } else if seconds < 3600 {
        format!("{} 分钟", seconds / 60)
    } else {
        format!("{} 小时", seconds / 3600)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Meta {
        Meta {
            name: "auto-0123456789abcdef".into(),
            project: "kiana".into(),
            cwd: "/tmp/kiana".into(),
            broker_pid: 11,
            child_pid: 12,
            started_at: 100,
            last_activity: 200,
            attached: true,
            offline: false,
            work: false,
            status: "waiting".into(),
            minutes: 3,
            title: "等你确认".into(),
        }
    }

    #[test]
    fn meta_round_trips_through_kiana_json() {
        let text = kiana_json::stringify_native(&sample().to_value());
        let value = kiana_json::parse_native(&text).unwrap();
        assert_eq!(Meta::from_value(&value), Some(sample()));
    }

    #[test]
    fn meta_rejects_other_versions() {
        let mut value = sample().to_value();
        value["version"] = json!(2);
        assert_eq!(Meta::from_value(&value), None);
        let mut value = sample().to_value();
        value.as_object_mut().unwrap().remove("version");
        assert_eq!(Meta::from_value(&value), None);
    }

    #[test]
    fn meta_tolerates_missing_optional_fields() {
        let mut value = sample().to_value();
        value.as_object_mut().unwrap().remove("status");
        value.as_object_mut().unwrap().remove("title");
        let parsed = Meta::from_value(&value).unwrap();
        assert_eq!(parsed.status, "idle");
        assert_eq!(parsed.title, "");
        assert_eq!(parsed.name, sample().name);
    }

    #[test]
    fn status_labels_include_unsent_drafts() {
        assert_eq!(status_label("working"), "在做");
        assert_eq!(status_label("waiting"), "等你确认");
        assert_eq!(status_label("done"), "做完了");
        assert_eq!(status_label("draft"), "有草稿");
        assert_eq!(status_label("idle"), "空闲");
        assert_eq!(status_label("other"), "空闲");
    }

    #[test]
    fn age_text_uses_the_largest_unit() {
        assert_eq!(age_text(5), "5 秒");
        assert_eq!(age_text(120), "2 分钟");
        assert_eq!(age_text(7200), "2 小时");
    }
}
