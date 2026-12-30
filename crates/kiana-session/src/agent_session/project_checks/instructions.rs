use super::*;
use kiana_resources::loader::instructions::{InstructionFile, InstructionOrigin};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Check {
    #[serde(default)]
    root: String,
    path: Option<String>,
    test_target: Option<String>,
    script: Option<String>,
    #[serde(default)]
    generated: bool,
    #[serde(default)]
    allow_zero: bool,
}

fn simple_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 120
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.:".contains(&b))
}

fn safe_relative(path: &str) -> bool {
    !path.is_empty()
        && !path.contains(['\\', ':', '$', '*', '|', ';', '<', '>', '&', '?', '~'])
        && !path.chars().any(char::is_control)
        && Path::new(path)
            .components()
            .all(|p| matches!(p, Component::Normal(_) | Component::CurDir))
}

fn inspect(
    base: &Path,
    relative: &str,
    allowed: &impl Fn(&Path) -> bool,
) -> Result<Option<PathBuf>, &'static str> {
    if !safe_relative(relative) {
        return Err("路径不是可核对的项目相对路径");
    }
    let mut path = base.to_path_buf();
    for part in Path::new(relative).components() {
        path.push(part);
        if !allowed(&path) {
            return Err("路径访问未获准");
        }
        match std::fs::symlink_metadata(&path) {
            Ok(m) if m.file_type().is_symlink() => return Err("路径经过符号链接"),
            Ok(_) => (),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err("路径不可访问"),
        }
    }
    Ok(Some(path))
}

fn check(
    base: &Path,
    spec: &Check,
    allowed: &impl Fn(&Path) -> bool,
) -> Result<String, &'static str> {
    if [&spec.path, &spec.script, &spec.test_target]
        .iter()
        .filter(|s| s.is_some())
        .count()
        != 1
    {
        return Err("每行仅声明一项");
    }
    if let Some(script) = &spec.script {
        if !simple_name(script) {
            return Err("复杂命令不会执行");
        }
        let file = inspect(base, "package.json", allowed)?.ok_or("缺少清单，不能证明脚本已删除")?;
        if !file.is_file() {
            return Err("清单不是普通文件");
        }
        let raw = bounded_read(&file)?;
        let json: serde_json::Value = serde_json::from_str(&raw).map_err(|_| "无法解析清单")?;
        let entries = json
            .get("scripts")
            .and_then(|v| v.as_object())
            .ok_or("无法核实 scripts 表")?;
        let version = kiana_memory::content_digest(raw.as_bytes());
        return Ok(match entries.get(script) {
            Some(v) if v.as_str().is_some_and(|s| !s.trim().is_empty()) => format!(
                "入口可查 · 清单版本 {} · 未核验依赖和运行结果",
                &version[..12]
            ),
            None => "已过期 · 清单中没有该脚本".into(),
            _ => return Err("脚本值不是有效文字"),
        });
    }
    let path = spec
        .path
        .as_ref()
        .or(spec.test_target.as_ref())
        .ok_or("未声明路径")?;
    if spec.test_target.is_some() && path.chars().any(char::is_whitespace) {
        return Err("测试目标须为单一路径，复杂命令不会执行");
    }
    let Some(found) = inspect(base, path, allowed)? else {
        if spec.generated
            || path
                .split('/')
                .any(|s| matches!(s, "target" | "dist" | "build" | "generated" | "out"))
        {
            return Err("文件可能尚未生成");
        }
        if path
            .split('/')
            .any(|s| matches!(s, "node_modules" | ".venv" | "vendor"))
        {
            return Err("依赖可能尚未安装");
        }
        return Ok("已过期 · 路径缺失".into());
    };
    if found.is_dir() || found.is_file() {
        Ok("入口可查 · 未运行".into())
    } else {
        Err("不是普通文件或目录")
    }
}

pub(super) fn report(
    root: &Path,
    files: &[InstructionFile],
    allowed: &impl Fn(&Path) -> bool,
    receipt: Option<&ProjectTestReceipt>,
) -> String {
    let Ok(root) = root.canonicalize() else {
        return "无法核实项目目录。".into();
    };
    let mut results = Vec::new();
    let mut workspace_version = None;
    for file in files {
        if !matches!(
            file.origin,
            InstructionOrigin::Project
                | InstructionOrigin::Subdirectory
                | InstructionOrigin::Import
                | InstructionOrigin::Rule
        ) || !Path::new(&file.path).starts_with(&root)
            || !allowed(Path::new(&file.path))
        {
            continue;
        }
        let Some(parent) = Path::new(&file.path).parent() else {
            continue;
        };
        let digest = kiana_memory::content_digest(file.content.as_bytes());
        let Some(relative) = parent.strip_prefix(&root).ok().and_then(Path::to_str) else {
            continue;
        };
        for (line, raw) in file.content.lines().enumerate() {
            let Some(annotation) = raw
                .trim()
                .strip_prefix("<!-- kiana-check ")
                .and_then(|s| s.strip_suffix(" -->"))
            else {
                continue;
            };
            if results.len() >= 100 {
                results.push("已达到 100 项上限，其余未检查。".into());
                return results.join("\n");
            }
            let mut base = parent.to_path_buf();
            let status = (|| {
                let spec: Check = serde_json::from_str(annotation).map_err(|_| "声明格式不支持")?;
                if !relative.is_empty() {
                    inspect(&root, relative, allowed)?.ok_or("指令目录已变化")?;
                }
                if !spec.root.is_empty() {
                    base = inspect(parent, &spec.root, allowed)?
                        .filter(|p| p.is_dir())
                        .ok_or("项目根目录不可用")?;
                }
                let mut text = check(&base, &spec, allowed)?;
                if let Some(evidence) = receipt
                    && let Some(target) = spec.test_target.as_ref()
                    && evidence.root == base
                    && &evidence.target == target
                    && text.starts_with("入口可查")
                    && workspace_version
                        .get_or_insert_with(|| crate::receipt::workspace_fingerprint(&base))
                        .as_deref()
                        == Some(evidence.version.as_str())
                {
                    text = match (evidence.collected, spec.allow_zero) {
                        (0, true) => "入口可查 · 回执为零项，声明允许".into(),
                        (0, false) => "需核对 · 本版本回执未收集测试".into(),
                        (n, _) => format!("本版本回执收集了 {n} 项"),
                    };
                }
                Ok::<_, &'static str>(text)
            })()
            .unwrap_or_else(|reason| format!("无法核实 · {reason}"));
            results.push(printable(&format!(
                "{}:{} · 根 {} · 指令版本 {} · {} · {}",
                file.path,
                line + 1,
                base.display(),
                &digest[..12],
                annotation,
                status
            )));
        }
    }
    if results.is_empty() {
        return "当前已加载的项目指令没有可检查的声明。".into();
    }
    results.join("\n")
}

#[cfg(test)]
mod tests;
