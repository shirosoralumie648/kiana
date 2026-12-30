//! Parse `kiana work auto` options. Anything unknown is a usage error.

use super::*;
use std::time::Duration;

#[derive(Clone, Debug)]
pub(super) struct Options {
    pub goal: String,
    pub project: PathBuf,
    pub max_cost: f64,
    pub max_time: Duration,
    pub max_rework: u32,
    pub max_parallel: u32,
    pub unattended: bool,
    pub confirm_legacy_workers_stopped: bool,
    pub allow_cmd: Vec<String>,
    pub write_scope: Vec<PathBuf>,
    pub network: Vec<String>,
    pub permissions: Option<PathBuf>,
    pub state_dir: PathBuf,
    pub json: bool,
    pub offline: bool,
    pub no_config: bool,
}

const MAX_GOAL: usize = 2048;

#[derive(Default)]
struct Raw {
    goal: Option<String>,
    project: Option<PathBuf>,
    max_cost: Option<f64>,
    max_time: Option<Duration>,
    max_rework: u32,
    max_parallel: u32,
    unattended: bool,
    confirm_legacy_workers_stopped: bool,
    allow_cmd: Vec<String>,
    write_scope: Vec<PathBuf>,
    network: Vec<String>,
    permissions: Option<PathBuf>,
    state_dir: Option<PathBuf>,
    json: bool,
    offline: bool,
    no_config: bool,
}

pub(super) fn parse(args: &[String]) -> Result<Options, String> {
    let cwd = std::env::current_dir().map_err(|error| error.to_string())?;
    let mut raw = Raw {
        max_rework: 2,
        max_parallel: 4,
        ..Raw::default()
    };
    parse_flags(args, &mut raw)?;
    validate(raw, &cwd)
}

fn parse_flags(args: &[String], out: &mut Raw) -> Result<(), String> {
    let mut index = 0;
    while index < args.len() {
        let text = args[index].as_str();
        let (flag, inline) = split_flag(text);
        match flag {
            "--goal" => out.goal = Some(value_of(args, &mut index, inline, flag)?),
            "--project" => {
                out.project = Some(PathBuf::from(value_of(args, &mut index, inline, flag)?))
            }
            "--max-cost" => {
                let text = value_of(args, &mut index, inline, flag)?;
                out.max_cost = Some(
                    text.parse::<f64>()
                        .map_err(|_| format!("invalid --max-cost: {text}"))?,
                );
            }
            "--max-time" => {
                let text = value_of(args, &mut index, inline, flag)?;
                out.max_time = Some(parse_duration(&text)?);
            }
            "--max-rework" => {
                let text = value_of(args, &mut index, inline, flag)?;
                out.max_rework = text
                    .parse::<u32>()
                    .map_err(|_| format!("invalid --max-rework: {text}"))?;
            }
            "--max-parallel" => {
                let text = value_of(args, &mut index, inline, flag)?;
                out.max_parallel = text
                    .parse::<u32>()
                    .map_err(|_| format!("invalid --max-parallel: {text}"))?;
            }
            "--unattended" => out.unattended = true,
            "--confirm-legacy-workers-stopped" if inline.is_none() => {
                out.confirm_legacy_workers_stopped = true;
            }
            "--allow-cmd" => out
                .allow_cmd
                .push(value_of(args, &mut index, inline, flag)?),
            "--write-scope" => out
                .write_scope
                .push(PathBuf::from(value_of(args, &mut index, inline, flag)?)),
            "--network" => out.network.push(value_of(args, &mut index, inline, flag)?),
            "--permissions" => {
                out.permissions = Some(PathBuf::from(value_of(args, &mut index, inline, flag)?))
            }
            "--state-dir" => {
                out.state_dir = Some(PathBuf::from(value_of(args, &mut index, inline, flag)?))
            }
            "--json" => out.json = true,
            "--offline" => out.offline = true,
            "--no-config" => out.no_config = true,
            _ => return Err(format!("unknown option: {text}")),
        }
        index += 1;
    }
    Ok(())
}

fn validate(raw: Raw, cwd: &Path) -> Result<Options, String> {
    let goal = raw.goal.ok_or("--goal is required")?;
    let goal = goal.trim().to_owned();
    if goal.is_empty()
        || goal.len() > MAX_GOAL
        || goal
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        return Err("--goal must be 1 to 2048 bytes of text".into());
    }
    let project = raw.project.unwrap_or_else(|| cwd.to_path_buf());
    let project = project
        .canonicalize()
        .map_err(|error| format!("--project: {error}"))?;
    if !project.is_dir() {
        return Err("--project must be a directory".into());
    }
    let max_cost = raw.max_cost.ok_or("--max-cost is required")?;
    if !max_cost.is_finite() || max_cost < 0.0 {
        return Err("--max-cost must be a non-negative number".into());
    }
    let max_time = raw.max_time.ok_or("--max-time is required")?;
    if raw.max_rework > 20 {
        return Err("--max-rework must be at most 20".into());
    }
    if !(1..=8).contains(&raw.max_parallel) {
        return Err("--max-parallel must be between 1 and 8".into());
    }
    let mut scopes = Vec::new();
    for raw_scope in raw.write_scope {
        let resolved = if raw_scope.is_absolute() {
            raw_scope
        } else {
            project.join(raw_scope)
        };
        let path = resolved
            .canonicalize()
            .map_err(|error| format!("--write-scope: {error}"))?;
        if !path.is_dir() {
            return Err("--write-scope must be a directory".into());
        }
        scopes.push(path);
    }
    if scopes.is_empty() {
        scopes.push(project.clone());
    }
    let state_dir = raw
        .state_dir
        .unwrap_or_else(|| project.join(".kiana").join("work-auto"));
    let state_dir = if state_dir.is_absolute() {
        state_dir
    } else {
        project.join(state_dir)
    };
    if state_dir
        .components()
        .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return Err("--state-dir must not contain '..'".into());
    }
    if project.starts_with(&state_dir) {
        return Err("--state-dir must not contain the project directory".into());
    }
    let mut permissions = raw.permissions;
    if let Some(path) = &permissions {
        let path = if path.is_absolute() {
            path.clone()
        } else {
            cwd.join(path)
        };
        if !path.is_file() {
            return Err(format!("--permissions: {} is not a file", path.display()));
        }
        permissions = Some(path);
    }

    Ok(Options {
        goal,
        project,
        max_cost,
        max_time,
        max_rework: raw.max_rework,
        max_parallel: raw.max_parallel,
        unattended: raw.unattended,
        confirm_legacy_workers_stopped: raw.confirm_legacy_workers_stopped,
        allow_cmd: raw.allow_cmd,
        write_scope: scopes,
        network: raw.network,
        permissions,
        state_dir,
        json: raw.json,
        offline: raw.offline,
        no_config: raw.no_config,
    })
}

fn split_flag(raw: &str) -> (&str, Option<String>) {
    match raw.split_once('=') {
        Some((name, value)) if name.starts_with("--") => (name, Some(value.to_owned())),
        _ => (raw, None),
    }
}

fn value_of(
    args: &[String],
    index: &mut usize,
    inline: Option<String>,
    flag: &str,
) -> Result<String, String> {
    if let Some(value) = inline {
        return Ok(value);
    }
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| format!("{flag} needs a value"))
}

fn parse_duration(raw: &str) -> Result<Duration, String> {
    let text = raw.trim();
    let (number, multiplier) = if let Some(value) = text.strip_suffix("ms") {
        (value, 0.001)
    } else if let Some(value) = text.strip_suffix('s') {
        (value, 1.0)
    } else if let Some(value) = text.strip_suffix('m') {
        (value, 60.0)
    } else if let Some(value) = text.strip_suffix('h') {
        (value, 3600.0)
    } else {
        (text, 1.0)
    };
    let value: f64 = number
        .trim()
        .parse()
        .map_err(|_| format!("invalid --max-time: {raw}"))?;
    let seconds = value * multiplier;
    if !seconds.is_finite() || seconds < 0.001 {
        return Err("--max-time must be a positive duration".into());
    }
    Duration::try_from_secs_f64(seconds).map_err(|_| format!("invalid --max-time: {raw}"))
}
