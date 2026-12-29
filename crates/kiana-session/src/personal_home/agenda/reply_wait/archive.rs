//! Finished waits are copied to private, bounded history before the live file is changed.
use super::*;

const PREFIX: &str = "personal-reply-wait-history-";
const HISTORY_LIMIT: usize = 4096;

fn path(root: &Path, id: u32) -> std::path::PathBuf {
    directory(root).join(format!("{PREFIX}{id}.json"))
}

pub(super) fn ensure_no_pending(root: &Path, id: u32) -> Result<(), String> {
    match fs::symlink_metadata(path(root, id)) {
        Ok(_) => Err(format!(
            "这条记录已有待完成的归档；请先重试 :work agenda wait archive {id}。"
        )),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err("无法检查待完成的归档。".into()),
    }
}

pub(super) fn ensure_live(root: &Path, data: &Waits, id: u32) -> Result<(), String> {
    if !data.waits.iter().any(|wait| wait.id == id) {
        return Err(format!(
            "未找到活动回信等待；归档记录可用 :work agenda wait history {id} 查看。"
        ));
    }
    ensure_no_pending(root, id)
}

fn read_history(root: &Path, id: u32, profile: &str) -> Result<ReplyWait, String> {
    let bytes = private_bytes(&path(root, id), BYTES).map_err(|_| "无法读取这条归档记录。")?;
    let data: Waits = serde_json::from_slice(&bytes).map_err(|_| "归档记录损坏。")?;
    if !matches!(data.schema_version, 2 | 3 | 4)
        || data.profile != profile
        || data.waits.len() != 1
        || data.waits[0].id != id
        || data.waits[0].status == ReplyWaitStatus::Waiting
        || !data.waits[0].valid(&data)
    {
        return Err("归档记录与当前档案不符或数据有误。".into());
    }
    Ok(data.waits.into_iter().next().expect("checked one wait"))
}

pub(super) fn preview(root: &Path) -> Result<String, String> {
    let data = Waits::read(root)?;
    let mut lines = vec!["已结束记录（归档后保留当前依据，但不能再重查来源；用 :work agenda wait archive <编号> 归档）：".to_owned()];
    for wait in data
        .waits
        .iter()
        .filter(|w| w.status != ReplyWaitStatus::Waiting)
    {
        lines.push(display::wait_line(wait));
    }
    if lines.len() == 1 {
        lines.push("没有可归档的记录。".into());
    }
    Ok(lines.join("\n"))
}

pub(super) fn archive(root: &Path, id: u32) -> Result<String, String> {
    let _lock = write_lock(root)?;
    let mut data = Waits::read(root)?;
    let Some(pos) = data.waits.iter().position(|w| w.id == id) else {
        read_history(root, id, &data.profile)?;
        return Ok(format!(
            "回信等待 #{id} 已归档；用 :work agenda wait history {id} 查看。"
        ));
    };
    let wait = &data.waits[pos];
    if wait.status == ReplyWaitStatus::Waiting {
        return Err("等待尚未结束，不能归档。".into());
    }
    let snapshot = Waits {
        schema_version: if !wait.goals.is_empty() {
            4
        } else if wait.mode == ReplyMode::Human {
            3
        } else {
            2
        },
        profile: data.profile.clone(),
        version: wait.revision,
        notify_inconclusive: false,
        waits: vec![wait.clone()],
    };
    let bytes = private_json(&snapshot).map_err(|_| "无法生成归档记录。")?;
    if bytes.len() as u64 > BYTES {
        return Err("归档记录过大。".into());
    }
    let target = path(root, id);
    match private_bytes(&target, BYTES) {
        Ok(existing) if existing == bytes => {}
        Ok(_) => return Err("同编号归档内容不同，原记录保留；请先保管并核对历史。".into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let entries = fs::read_dir(directory(root)).map_err(|_| "无法读取归档目录。")?;
            let mut count = 0;
            for entry in entries {
                let entry = entry.map_err(|_| "无法读取归档目录。")?;
                if entry.file_name().to_string_lossy().starts_with(PREFIX) {
                    count += 1;
                    if count >= HISTORY_LIMIT {
                        return Err("归档已达 4096 条上限，原记录保留。".into());
                    }
                }
            }
            write_atomic(&target, &bytes, AtomicWriteMode::Private)
                .map_err(|_| "无法保存归档，原记录保留，可重试。")?;
        }
        Err(_) => return Err("无法读取已有归档，原记录保留。".into()),
    }
    data.waits.remove(pos);
    data.version = data.next_version()?;
    save(root, &data)?;
    Ok(format!(
        "已归档回信等待 #{id}；用 :work agenda wait history {id} 查看。"
    ))
}

pub(super) fn history(root: &Path, id: u32) -> Result<String, String> {
    let data = Waits::read(root)?;
    let wait = read_history(root, id, &data.profile)?;
    let detail = display::wait_detail(&wait).replace(
        &format!("回查 :work agenda wait check {}", wait.id),
        "归档为当时的依据，不能再重查来源",
    );
    Ok(format!(
        "归档：{}\n    {}",
        display::wait_line(&wait),
        detail
    ))
}
