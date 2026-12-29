//! Opt-in, local PR check watches. No GitHub writes are performed here.
use super::*;
use crate::integrations::commands::pr::fetch_watched_pr;
use crate::integrations::commands::pr_checks::{
    CheckVisibility, CheckWatchState, PrCheckSnapshot, RequiredOutcome, classify,
    evaluate_authoritative_watch, format_report,
};
use tokio_util::sync::CancellationToken;

const VERSION: u32 = 1;
const MAX_WATCHES: usize = 64;
const MAX_FILE: u64 = 1024 * 1024;

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct PrWatchError(pub(crate) String);

impl From<String> for PrWatchError {
    fn from(value: String) -> Self {
        Self(value)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrWatchNotice {
    pub event: String,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PrWatchRefresh {
    pub notices: Vec<PrWatchNotice>,
    pub failures: Vec<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Store {
    version: u32,
    owner: String,
    watches: BTreeMap<String, Watch>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Watch {
    repository: String,
    number: u64,
    generation: String,
    revision: u64,
    state: CheckWatchState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_report: Option<String>,
    notice: Option<SavedNotice>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedNotice {
    event: String,
    text: String,
    head: String,
    checks: Vec<String>,
}

fn key(repository: &str, number: u64) -> Result<String> {
    let parts: Vec<_> = repository.split('/').collect();
    if parts.len() != 2
        || parts.iter().any(|part| {
            part.is_empty()
                || matches!(*part, "." | "..")
                || part.len() > 100
                || part.starts_with('-')
                || !part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        })
        || number == 0
    {
        return Err("请提供有效的 GitHub owner/repo 和 PR 编号。".into());
    }
    Ok(format!("{}#{number}", repository.to_ascii_lowercase()))
}

fn with_store<T>(
    root: &Path,
    expected_owner: Option<&str>,
    write: bool,
    f: impl FnOnce(&mut Store) -> Result<T>,
) -> Result<T> {
    let profile = load(root).map_err(error)?.ok_or("请先打开个人工作台。")?;
    if expected_owner.is_some_and(|owner| owner != profile.profile_id) {
        return Err("工作台档案已切换。".into());
    }
    let dir = directory(root);
    let _lock = FileLock::acquire_with_timeout(dir.join("pr-watches.lock"), Duration::from_secs(5))
        .map_err(error)?;
    let path = dir.join(format!("pr-watches-{}.json", profile.profile_id));
    let mut store = match private_bytes(&path, MAX_FILE) {
        Ok(bytes) => serde_json::from_slice::<Store>(&bytes).map_err(error)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => Store {
            version: VERSION,
            owner: profile.profile_id.clone(),
            watches: BTreeMap::new(),
        },
        Err(e) => return Err(error(e)),
    };
    if store.version != VERSION
        || store.owner != profile.profile_id
        || store.watches.len() > MAX_WATCHES
        || store
            .watches
            .iter()
            .any(|(id, w)| key(&w.repository, w.number).ok().as_ref() != Some(id))
    {
        return Err("PR 关注档案无效或属于其他档案。".into());
    }
    let result = f(&mut store)?;
    if write {
        if load(root).map_err(error)?.as_ref().map(|p| &p.profile_id) != Some(&profile.profile_id) {
            return Err("工作台档案已切换。".into());
        }
        let data = private_json(&store).map_err(error)?;
        if data.len() as u64 > MAX_FILE {
            return Err("PR 关注档案已满。".into());
        }
        write_atomic(&path, &data, AtomicWriteMode::Private).map_err(error)?;
    }
    Ok(result)
}

pub(crate) fn command(root: &Path, args: &[&str]) -> Result<String> {
    match args {
        ["pr-watch", repo, number] | ["pr-unwatch", repo, number] => {
            let number: u64 = number.parse().map_err(|_| "PR 编号无效。")?;
            let id = key(repo, number)?;
            with_store(root, None, true, |store| {
                if args[0] == "pr-unwatch" {
                    if store.watches.remove(&id).is_none() { return Err("没有关注这个 PR。".into()); }
                    return Ok(format!("已取消关注 {id}。"));
                }
                if store.watches.contains_key(&id) { return Ok(format!("已关注 {id}。")); }
                if store.watches.len() >= MAX_WATCHES { return Err("PR 关注数量已满。".into()); }
                store.watches.insert(id.clone(), Watch {
                    repository: repo.to_ascii_lowercase(), number,
                    generation: uuid::Uuid::new_v4().to_string(), revision: 0,
                    state: CheckWatchState::default(), last_report: None, notice: None,
                });
                Ok(format!("已关注 {id}。工作台将只读核对必需检查。"))
            })
        }
        ["pr-watches"] => with_store(root, None, false, |store| {
            if store.watches.is_empty() { Ok("没有关注 PR。".into()) }
            else { Ok(format!("关注的 PR（上次读取，可能已过时）：\n{}", store.watches.iter().map(|(id, watch)| format!("{id}\n{}", watch.last_report.as_deref().unwrap_or("尚未读取"))).collect::<Vec<_>>().join("\n\n"))) }
        }),
        _ => Err("用法：/work pr-watch <owner/repo> <编号> | pr-unwatch <owner/repo> <编号> | pr-watches".into()),
    }
}

pub(crate) async fn refresh(
    root: &Path,
    owner: &str,
    _visible: &BTreeSet<String>,
    cancel: &CancellationToken,
) -> Result<PrWatchRefresh> {
    let root = root.to_path_buf();
    let owner = owner.to_owned();
    let read_root = root.clone();
    let read_owner = owner.clone();
    let watches = tokio::task::spawn_blocking(move || {
        with_store(&read_root, Some(&read_owner), false, |store| {
            Ok(store.watches.clone())
        })
    })
    .await
    .map_err(|_| "PR 关注读取中断。")??;
    let mut result = PrWatchRefresh::default();
    for (id, watch) in watches {
        if cancel.is_cancelled() {
            return Err("PR 关注读取已取消。".into());
        }
        let snapshot = fetch_watched_pr(&root, &watch.repository, watch.number, cancel).await;
        if cancel.is_cancelled() {
            return Err("PR 关注读取已取消。".into());
        }
        let write_root = root.clone();
        let write_owner = owner.clone();
        let write_id = id.clone();
        let write_cancel = cancel.clone();
        let recorded = tokio::task::spawn_blocking(move || {
            if write_cancel.is_cancelled() {
                return Err("PR 关注读取已取消。".into());
            }
            record_snapshot(&write_root, &write_owner, &write_id, &watch, snapshot)
        })
        .await
        .map_err(|_| "PR 关注保存中断。")?;
        match recorded {
            Ok(Some(notice)) => result.notices.push(notice),
            Ok(None) => {}
            Err(error) => result.failures.push(format!("{id}：{error}")),
        }
    }
    Ok(result)
}

fn record_snapshot(
    root: &Path,
    owner: &str,
    id: &str,
    watch: &Watch,
    snapshot: Result<PrCheckSnapshot>,
) -> Result<Option<PrWatchNotice>> {
    let mut snapshot = snapshot?;
    if snapshot.pull_request != watch.number
        || !snapshot.repository.eq_ignore_ascii_case(&watch.repository)
    {
        return Err("查询到的 PR 身份与关注项不一致。".into());
    }
    snapshot.repository = watch.repository.clone();
    let report = classify(&snapshot);
    if matches!(&snapshot.visibility, CheckVisibility::Incomplete(_)) {
        return Err(format_report(&snapshot, &report));
    }
    if let RequiredOutcome::Incomplete(gap) = &report.required {
        if !gap.reasons.is_empty() {
            return Err(format_report(&snapshot, &report));
        }
    }
    with_store(root, Some(owner), true, |store| {
        let Some(current) = store.watches.get_mut(id) else {
            return Ok(None);
        };
        apply_checked(current, watch, &snapshot, &BTreeSet::new())
    })
}

fn apply_checked(
    current: &mut Watch,
    observed: &Watch,
    snapshot: &PrCheckSnapshot,
    visible: &BTreeSet<String>,
) -> Result<Option<PrWatchNotice>> {
    if current.generation != observed.generation || current.revision != observed.revision {
        return Err("PR 关注已更新，请重试。".into());
    }
    apply_observation(current, snapshot, visible)
}

fn apply_observation(
    current: &mut Watch,
    snapshot: &PrCheckSnapshot,
    _visible: &BTreeSet<String>,
) -> Result<Option<PrWatchNotice>> {
    let evaluation = evaluate_authoritative_watch(&mut current.state, snapshot);
    current.revision = current.revision.checked_add(1).ok_or("PR 关注版本已满。")?;
    let report_text = format_report(snapshot, &evaluation.report);
    current.last_report = Some(report_text.clone());
    let text = format!("必需检查已通过 · {report_text}");
    if let Some(notice) = evaluation.report.notification {
        let saved = SavedNotice {
            event: uuid::Uuid::new_v4().to_string(),
            text,
            head: notice.head_sha,
            checks: notice.passed_required,
        };
        let result = PrWatchNotice {
            event: saved.event.clone(),
            text: saved.text.clone(),
        };
        current.notice = Some(saved);
        return Ok(Some(result));
    }
    let valid = current.notice.as_ref().is_some_and(|saved| {
        saved.head == snapshot.head_sha && matches!(&evaluation.report.required, RequiredOutcome::Passed { checks } if checks == &saved.checks)
    });
    if !valid {
        current.notice = None;
    }
    if let Some(saved) = current.notice.as_mut() {
        saved.text = text;
        return Ok(Some(PrWatchNotice {
            event: saved.event.clone(),
            text: saved.text.clone(),
        }));
    }
    Ok(None)
}

pub(crate) async fn review(
    root: &Path,
    owner: &str,
    event: &str,
    cancel: &CancellationToken,
) -> Result<String> {
    let root = root.to_path_buf();
    let owner = owner.to_owned();
    let event = event.to_owned();
    let read_root = root.clone();
    let read_owner = owner.clone();
    let read_event = event.clone();
    let watch = tokio::task::spawn_blocking(move || {
        with_store(&read_root, Some(&read_owner), false, |store| {
            store
                .watches
                .values()
                .find(|w| w.notice.as_ref().is_some_and(|n| n.event == read_event))
                .cloned()
                .ok_or_else(|| "PR 提醒已失效。".to_owned())
        })
    })
    .await
    .map_err(|_| "PR 提醒读取中断。")??;
    let snapshot = fetch_watched_pr(&root, &watch.repository, watch.number, cancel).await?;
    let report = classify(&snapshot);
    let saved = watch.notice.as_ref().ok_or("PR 提醒已失效。")?;
    if snapshot.head_sha != saved.head
        || !matches!(&report.required, RequiredOutcome::Passed { checks } if checks == &saved.checks)
    {
        return Err("PR 提醒已失效，请重新核对。".into());
    }
    tokio::task::spawn_blocking(move || {
        with_store(&root, Some(&owner), false, |store| {
            let id = key(&watch.repository, watch.number)?;
            let unchanged = store.watches.get(&id).is_some_and(|current| {
                current.generation == watch.generation
                    && current.notice.as_ref().is_some_and(|n| n.event == event)
            });
            if !unchanged {
                return Err("PR 提醒已失效，请重新核对。".into());
            }
            Ok(format_report(&snapshot, &report))
        })
    })
    .await
    .map_err(|_| "PR 提醒复核中断。")?
}

#[cfg(test)]
#[path = "pr_watch_tests.rs"]
mod tests;

/// Clear only an explicitly acknowledged local notice. No remote action.
pub(crate) fn dismiss(root: &Path, owner: &str, event: &str) -> Result<()> {
    with_store(root, Some(owner), true, |store| {
        let watch = store
            .watches
            .values_mut()
            .find(|watch| {
                watch
                    .notice
                    .as_ref()
                    .is_some_and(|notice| notice.event == event)
            })
            .ok_or("PR 提醒已失效。")?;
        watch.revision = watch.revision.checked_add(1).ok_or("PR 关注版本已满。")?;
        watch.notice = None;
        Ok(())
    })
}
