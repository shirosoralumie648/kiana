//! A bounded, owner-requested view of local Git history. The report never
//! becomes a system message, permission grant, persistent memory or edit.
use super::*;
use crate::integrations::git::{GitRunner, SystemGitRunner};
use std::time::Duration;

const UNKNOWN: &str = "无法核实本地历史。请检查仓库根目录、读取权限、对象和查询限额。";
const USAGE: &str = "用法 /context history <项目内文件> <字面量>。含空格的路径可用双引号。";
const LIMIT: usize = 6 * 1024;

impl AgentSession {
    pub async fn project_file_history(&self, arguments: &str) -> Result<String, String> {
        let allowed = self.check_local_reader()?;
        let (name, term) = arguments
            .trim_start()
            .strip_prefix('"')
            .and_then(|quoted| quoted.split_once('"'))
            .or_else(|| arguments.trim().split_once(char::is_whitespace))
            .ok_or(USAGE)?;
        let root = Path::new(&self.core.cwd)
            .canonicalize()
            .map_err(|_| UNKNOWN)?;
        tokio::time::timeout(
            Duration::from_secs(12),
            report(&root, name, term.trim(), allowed),
        )
        .await
        .map_err(|_| "历史查询超时，先核对当前测试。".to_string())?
        .map_err(str::to_owned)
    }
}

fn relative(
    root: &Path,
    path: &str,
    allowed: &impl Fn(&Path) -> bool,
) -> Result<PathBuf, &'static str> {
    let name = Path::new(path);
    if path.is_empty()
        || path.len() > 384
        || path.chars().any(char::is_control)
        || !name
            .components()
            .all(|c| matches!(c,Component::Normal(part) if !part.eq_ignore_ascii_case(".git")))
    {
        return Err(USAGE);
    }
    let full = root.join(name);
    if !allowed(&full) {
        return Err(UNKNOWN);
    }
    // Stop at the first existing ancestor, even for a name that was removed
    // by a rename. A symlink cannot grant access to an unreadable old path.
    let existing = full
        .ancestors()
        .find(|p| p.symlink_metadata().is_ok())
        .ok_or(UNKNOWN)?;
    if existing.canonicalize().map_err(|_| UNKNOWN)? != existing {
        return Err(UNKNOWN);
    }
    Ok(full)
}

async fn read_git(root: &Path, args: &[&str]) -> Result<String, &'static str> {
    let mut command = vec![
        "--no-pager",
        "--literal-pathspecs",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "log.showSignature=false",
        "-c",
        "color.ui=false",
    ];
    command.extend_from_slice(args);
    let result = SystemGitRunner::local_history()
        .run(root, &command, 128 * 1024, &CancellationToken::new())
        .await
        .map_err(|_| UNKNOWN)?;
    if !result.success() || result.truncated {
        return Err(UNKNOWN);
    }
    String::from_utf8(result.stdout).map_err(|_| UNKNOWN)
}

fn commit_id(id: &str) -> bool {
    matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit())
}

fn quote(text: &str) -> String {
    // Remove control and bidi formatting codes before rendering a quote.
    let text = printable(text).replace(
        [
            '\u{202a}', '\u{202b}', '\u{202c}', '\u{202d}', '\u{202e}', '\u{2066}', '\u{2067}',
            '\u{2068}', '\u{2069}',
        ],
        "",
    );
    text.chars().take(210).collect()
}

struct Record<'a> {
    id: &'a str,
    subject: &'a str,
    path: &'a str,
    previous: &'a str,
    reverts: Option<&'a str>,
}

fn parse<'a>(raw: &'a str, mut path: &'a str) -> Result<Vec<Record<'a>>, &'static str> {
    let mut records = Vec::new();
    let mut fields = raw.split_terminator('\0');
    while let Some(id) = fields.next() {
        if !commit_id(id) || records.len() >= 30 {
            return Err(UNKNOWN);
        }
        let subject = fields.next().ok_or(UNKNOWN)?;
        let body = fields.next().ok_or(UNKNOWN)?;
        let status = fields.next().ok_or(UNKNOWN)?.trim_start_matches('\n');
        let previous = fields.next().ok_or(UNKNOWN)?;
        if status.starts_with('R') {
            if fields.next() != Some(path) {
                return Err(UNKNOWN);
            }
        } else if previous != path || !matches!(status, "M" | "A" | "T" | "D") {
            return Err(UNKNOWN);
        }
        let reverts = body.lines().find_map(|line| {
            line.strip_prefix("This reverts commit ")?
                .strip_suffix('.')
                .filter(|id| commit_id(id))
        });
        records.push(Record {
            id,
            subject,
            path,
            previous,
            reverts,
        });
        path = previous;
        // A fresh add without a tracked rename ends this chain. Do not
        // attach an unrelated file deleted at the same path years earlier.
        if status == "A" {
            break;
        }
    }
    Ok(records)
}

async fn matching_lines(
    root: &Path,
    record: &Record<'_>,
    term: &str,
) -> Result<Vec<String>, &'static str> {
    let rename = record.previous != record.path;
    let mut args = vec![
        "show",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--no-show-signature",
        "--no-notes",
        "--format=",
        "--unified=0",
        "-M",
        record.id,
        "--",
        record.path,
    ];
    if rename {
        args.push(record.previous);
    }
    let patch = read_git(root, &args).await?;
    let snippets = patch
        .lines()
        .filter(|line| {
            line.starts_with(['+', '-'])
                && !line.starts_with("+++ ")
                && !line.starts_with("--- ")
                && line.contains(term)
        })
        .take(2)
        .map(quote)
        .collect::<Vec<_>>();
    Ok(snippets)
}

async fn report(
    root: &Path,
    name: &str,
    term: &str,
    allowed: impl Fn(&Path) -> bool,
) -> Result<String, &'static str> {
    if term.is_empty() || term.len() > 80 || term.chars().any(char::is_control) {
        return Err(USAGE);
    }
    let file = relative(root, name, &allowed)?;
    if !file.is_file() {
        return Err(UNKNOWN);
    }
    let name = file
        .strip_prefix(root)
        .map_err(|_| UNKNOWN)?
        .to_str()
        .ok_or(UNKNOWN)?
        .to_owned();
    #[cfg(windows)]
    let name = name.replace(std::path::MAIN_SEPARATOR, "/");
    let location = read_git(
        root,
        &["rev-parse", "--show-toplevel", "--is-shallow-repository"],
    )
    .await?;
    let mut location = location.lines();
    if Path::new(location.next().ok_or(UNKNOWN)?)
        .canonicalize()
        .map_err(|_| UNKNOWN)?
        != root
    {
        return Err(UNKNOWN);
    }
    let shallow = location.next() != Some("false");
    let metadata = read_git(
        root,
        &[
            "log",
            "--follow",
            "--no-ext-diff",
            "--no-textconv",
            "--no-show-signature",
            "--no-notes",
            "--no-color",
            "--format=%H%x00%s%x00%b",
            "--max-count=30",
            "--name-status",
            "-z",
            "-M",
            "HEAD",
            "--",
            &name,
        ],
    )
    .await?;
    let history = parse(&metadata, &name)?;
    let mut text =
        "本机提交摘录 · 仅作资料。现行兼容要求和改动动机均未知，请用当前测试核实。".to_string();
    if shallow {
        text.push_str("\n浅克隆，早期历史可能缺失。")
    }
    let mut references = std::collections::BTreeSet::new();
    let mut kept = 0;
    for record in history {
        if relative(root, record.previous, &allowed).is_err() {
            text.push_str("\n旧路径无法核实，停止追溯。");
            break;
        }
        let rename = record.previous != record.path;
        let snippets = matching_lines(root, &record, term).await?;
        let mut reasons = Vec::new();
        if references.remove(record.id) {
            reasons.push("撤销记录的明确引用")
        }
        if rename {
            reasons.push("可追溯改名")
        }
        if !snippets.is_empty() {
            reasons.push("同路径字面改动")
        }
        if reasons.is_empty() {
            continue;
        }
        let mut row = format!(
            "\n{} · {} · {}\n  标题原文 {}",
            record.id,
            quote(record.path),
            reasons.join("、"),
            quote(record.subject)
        );
        if rename {
            row.push_str(&format!("\n  旧路径 {}", quote(record.previous)));
        }
        if let Some(link) = record.reverts {
            references.insert(link);
            row.push_str(&format!("\n  提交说明引用撤销 {link}"));
        }
        for snippet in snippets {
            row.push_str(&format!("\n  {snippet}"));
        }
        if text.len() + row.len() + 200 > LIMIT {
            text.push_str("\n已到摘录长度上限。");
            break;
        }
        text.push_str(&row);
        kept += 1;
        if kept >= 3 {
            break;
        }
    }
    if kept == 0 {
        text.push_str("\n没有可引用的相关变更。")
    }
    if !references.is_empty() {
        text.push_str("\n部分被引用的提交未能在本次范围内复核。")
    }
    Ok(text)
}

#[cfg(test)]
mod tests;
