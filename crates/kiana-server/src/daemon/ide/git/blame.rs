//! Parses Git porcelain blame output into source ranges and commit attribution.

use std::collections::HashMap;
use std::path::Path;

use serde::Serialize;
use serde_json::{Value, json};

use super::{IdeError, Repository, git_failed, object_id, workspace_file};

#[derive(Serialize)]
struct BlameRange<'a> {
    start_line: u64,
    end_line: u64,
    sha: &'a str,
    author: &'a str,
    timestamp: String,
    summary: &'a str,
}

#[derive(Default)]
struct Attribution<'a> {
    author: &'a str,
    time: Option<i64>,
    summary: &'a str,
}

pub(in crate::daemon::transport::ide) fn blame(root: &Path, path: &str) -> Result<Value, IdeError> {
    let (relative, _) = workspace_file(root, path, false)?;
    let relative = super::wire_path(&relative);
    let repository = Repository::discover(root)?.ok_or_else(git_failed)?;
    let output = repository.run(&["blame", "--porcelain", "--", &relative])?;
    let output = String::from_utf8_lossy(&output);
    Ok(json!(porcelain(&output)))
}

fn porcelain(text: &str) -> Vec<BlameRange<'_>> {
    let mut attributions = HashMap::<&str, Attribution<'_>>::new();
    let mut ranges: Vec<BlameRange<'_>> = Vec::new();
    let mut lines = text.lines();
    while let Some(header) = lines.next() {
        let mut fields = header.split_whitespace();
        let Some(sha) = fields.next().filter(|sha| object_id(sha)) else {
            continue;
        };
        let Some(line) = fields.nth(1).and_then(|line| line.parse::<u64>().ok()) else {
            continue;
        };
        let attribution = attributions.entry(sha).or_default();
        for entry in lines.by_ref().take_while(|entry| !entry.starts_with('\t')) {
            if let Some(author) = entry.strip_prefix("author ") {
                attribution.author = author;
            } else if let Some(time) = entry.strip_prefix("author-time ") {
                attribution.time = time.parse().ok();
            } else if let Some(summary) = entry.strip_prefix("summary ") {
                attribution.summary = summary;
            }
        }
        if let Some(previous) = ranges.last_mut()
            && previous.sha == sha
            && previous.end_line.checked_add(1) == Some(line)
        {
            previous.end_line = line;
            continue;
        }
        ranges.push(BlameRange {
            start_line: line,
            end_line: line,
            sha,
            author: if attribution.author.is_empty() {
                "Unknown"
            } else {
                attribution.author
            },
            timestamp: iso_time(attribution.time.unwrap_or_default()),
            summary: attribution.summary,
        });
    }
    ranges
}

fn iso_time(seconds: i64) -> String {
    // Gregorian civil date from Unix days. Shifting the calendar to start in
    // March keeps leap days at the end of the year within each 400-year era.
    let days = seconds.div_euclid(86_400) + 719_468;
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36524 - day_of_era / 146096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let march_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * march_month + 2) / 5 + 1;
    let month = (march_month + 2) % 12 + 1;
    let year = days.div_euclid(146_097) * 400 + year_of_era + i64::from(month <= 2);
    let time = seconds.rem_euclid(86_400);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        time / 3600,
        time / 60 % 60,
        time % 60
    )
}
