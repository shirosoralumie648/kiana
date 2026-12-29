//! Opt-in source-grounded writing: extract points from the sources the owner
//! can see, let the owner choose them, and link each drafted paragraph back
//! to an exact source version and byte range.
use super::*;
const TAG: &str = "[team-source]";
const POINTS_MARKER: &str = "\n```team-source-points\n";
const MAX_POINTS: usize = 64;
const MAX_LINKS: usize = 64;
pub(super) const MAX_TRIES: u32 = 3;
const TOTAL: usize = 32 * 1024;
const SENT_LIMIT: usize = 8 * 1024;
const QUOTE_LIMIT: usize = 1024;
const POINT_LIMIT: usize = 1024;
mod commands;
pub(super) use commands::{apply_source, local};
mod link;
pub(super) use link::{add_view, capture, view};

pub(super) const EXTRACT_SYSTEM: &str = r#"Read only the sources supplied in this request. Return ONLY one JSON object:
{"points":[{"text":"a short claim in your own words","quote":"an exact substring of the source text","source":"source id","version":"sha256","start":0,"end":0,"stance":"supports"}]}
Every quote must be copied exactly from that source's text. start and end are the zero-based UTF-8 byte offsets (end exclusive) of the quote inside the source text and must match it exactly. Use only the source id, version and byte range from the source. stance is "supports" or "refutes". Merge repeated claims that take the same stance; keep opposite stances separate. When the source is truncated or no exact quote is visible, leave quote, source, version, start and end empty and still report the claim as text only. Never invent a quote, source, version or byte range."#;

pub(super) const DRAFT_GUIDANCE: &str = r#"

Source-grounded drafting. member.knowledge lists only the owner-confirmed source points. Each point has an id, text, stance and sources: exact source id, version and UTF-8 byte span. Use only these selected points as source material; never cite an unselected source or point. unsourcedUserPoints are the owner's own points and have no source: do not invent a source or quote for them. After the complete deliverable append exactly one fenced JSON block:
```team-source-points
{"links":[{"paragraph":[0,120],"point":"p1","source":"knowledge:writer:背景","version":"<sha256>","start":0,"end":20}]}
```
paragraph is the zero-based UTF-8 byte range (end exclusive) of one paragraph of your deliverable text; a paragraph is a group of consecutive non-empty lines separated by blank lines, and its range excludes the trailing newline; source, version, start and end must exactly copy one source reference of that point. A verified link only means the quote exists at that source version and byte range, not that it supports the whole paragraph. Add no text after the block."#;

fn is_false(value: &bool) -> bool {
    !*value
}
fn is_zero(value: &u32) -> bool {
    *value == 0
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Snapshot {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) role: String,
    pub(super) sha256: String,
    pub(super) bytes: usize,
    pub(super) sent: usize,
    pub(super) paragraphs: Vec<[usize; 2]>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Stance {
    Supports,
    Refutes,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Reference {
    pub(super) source: String,
    pub(super) version: String,
    pub(super) start: usize,
    pub(super) end: usize,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Point {
    pub(super) id: String,
    pub(super) text: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) quote: String,
    pub(super) stance: Stance,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) sources: Vec<Reference>,
    pub(super) chosen: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(super) pending: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(super) full: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct UserPoint {
    pub(super) id: String,
    pub(super) text: String,
    pub(super) chosen: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Link {
    pub(super) paragraph: [usize; 2],
    pub(super) point: String,
    pub(super) source: String,
    pub(super) version: String,
    pub(super) start: usize,
    pub(super) end: usize,
    #[serde(default)]
    pub(super) verified: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(super) stale: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Ledger {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) step: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) sources: Vec<Snapshot>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) points: Vec<Point>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) user_points: Vec<UserPoint>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) links: Vec<Link>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(super) confirmed: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(super) extracted: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(super) extracting: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(super) invalid: bool,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(super) tries: u32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(super) seq: u32,
}

impl Ledger {
    pub(super) fn is_empty(&self) -> bool {
        self.step.is_empty()
            && self.sources.is_empty()
            && self.points.is_empty()
            && self.user_points.is_empty()
            && self.links.is_empty()
            && !self.confirmed
            && !self.extracted
            && !self.extracting
            && !self.invalid
            && self.tries == 0
            && self.seq == 0
    }
}
pub(super) fn enabled(step: &Step) -> bool {
    step.project.is_empty() && step.instruction.lines().any(|line| line.trim() == TAG)
}
pub(super) fn validate(flow: &Flow) -> Result<()> {
    let mut seen = 0;
    for step in &flow.steps {
        if step.instruction.lines().any(|line| line.trim() == TAG) {
            ensure(step.project.is_empty(), "资料写作只用于文字步骤。")?;
            ensure(
                step.return_to.is_empty() && required_inputs::producer_guidance(step)?.is_none(),
                "资料写作步骤不能是退回修改步骤或必需输入的生产者。",
            )?;
            ensure(
                !step
                    .instruction
                    .lines()
                    .map(str::trim)
                    .any(|line| line == "[team-evidence]" || line.starts_with("[team-agree]")),
                "资料写作步骤不能同时使用 [team-evidence] 或 [team-agree]。",
            )?;
            seen += 1;
        }
    }
    ensure(seen <= 1, "每个流程只能有一个步骤启用 [team-source]。")?;
    Ok(())
}
pub(super) fn validate_ledger(run: &Run) -> Result<()> {
    let l = &run.source_writing;
    if l.step.is_empty() {
        ensure(
            l.sources.is_empty()
                && l.points.is_empty()
                && l.user_points.is_empty()
                && l.links.is_empty()
                && !l.confirmed
                && !l.extracted
                && !l.extracting
                && !l.invalid
                && l.tries == 0
                && l.seq == 0,
            "资料写作记录无效。",
        )?;
        return Ok(());
    }
    let i = run.index(&l.step)?;
    ensure(
        enabled(&run.flow.steps[i])
            && l.sources.len() <= 32
            && l.points.len() + l.user_points.len() <= MAX_POINTS
            && l.links.len() <= MAX_LINKS
            && l.points.iter().all(|p| {
                label(&p.id, 32) && text(&p.text, POINT_LIMIT) && p.quote.len() <= QUOTE_LIMIT
            })
            && l.user_points
                .iter()
                .all(|p| label(&p.id, 32) && text(&p.text, POINT_LIMIT))
            && l.links.iter().all(|k| {
                k.start < k.end
                    && k.end <= TOTAL
                    && k.paragraph[0] < k.paragraph[1]
                    && k.paragraph[1] <= TOTAL
                    && label(&k.point, 32)
                    && label(&k.source, 256)
                    && label(&k.version, 128)
            }),
        "资料写作记录无效。",
    )
}
pub(super) fn prepare(run: &mut Run) {
    if let Some(step) = run.flow.steps.iter().find(|step| enabled(step)) {
        run.source_writing.step = step.id.clone();
    }
}
fn bounded(s: &str, range: [usize; 2]) -> Option<&str> {
    (range[0] < range[1])
        .then(|| s.get(range[0]..range[1]))
        .flatten()
}
fn paragraphs(body: &str) -> Vec<[usize; 2]> {
    let mut out = Vec::new();
    let mut cur: Option<[usize; 2]> = None;
    let mut at = 0usize;
    for line in body.split_inclusive('\n') {
        let begin = at;
        at += line.len();
        let end = begin + line.trim_end_matches('\n').len();
        if line.trim().is_empty() {
            if let Some(p) = cur.take() {
                out.push(p);
            }
            continue;
        }
        match &mut cur {
            Some(p) => p[1] = end,
            None => cur = Some([begin, end]),
        }
    }
    if let Some(p) = cur {
        out.push(p);
    }
    out
}
struct Material {
    id: String,
    name: String,
    role: String,
    text: String,
}

fn materials(run: &Run, i: usize) -> Vec<Material> {
    let mut out = Vec::new();
    if let Ok(role) = run.role(i) {
        // 流程校验保证有角色；缺失按无资料处理。
        for resource in &role.knowledge {
            out.push(Material {
                id: format!("knowledge:{}:{}", role.id, resource.name),
                name: resource.name.clone(),
                role: role.id.clone(),
                text: resource.text.clone(),
            });
        }
    }
    let step = &run.flow.steps[i];
    if run.flow.gets_reference(step)
        && let Some(source) = &run.source
    {
        out.push(Material {
            id: "@reference".into(),
            name: source.title.clone(),
            role: String::new(),
            text: source.text.clone(),
        });
    }
    for id in &step.after {
        let Ok(k) = run.index(id) else { continue }; // 已校验的步骤 id 不会缺失。
        let Some(delivery) = run.stages[k].output() else {
            continue;
        };
        out.push(Material {
            id: id.clone(),
            name: run.flow.steps[k].name.clone(),
            role: String::new(),
            text: delivery.content().to_owned(),
        });
    }
    out
}

fn material_text(run: &Run, i: usize, source: &str) -> Option<String> {
    materials(run, i)
        .into_iter()
        .find(|m| m.id == source)
        .map(|m| m.text)
}

fn snapshots(run: &Run, i: usize) -> Vec<Snapshot> {
    let items = materials(run, i);
    let count = items.len();
    let mut left = TOTAL;
    let mut out = Vec::with_capacity(count);
    for (k, item) in items.iter().enumerate() {
        let share = left / (count - k);
        let mut sent = share.min(SENT_LIMIT).min(item.text.len());
        while sent > 0 && !item.text.is_char_boundary(sent) {
            sent -= 1;
        }
        left -= sent;
        out.push(Snapshot {
            id: item.id.clone(),
            name: item.name.clone(),
            role: item.role.clone(),
            sha256: sha256_hex(item.text.as_bytes()),
            bytes: item.text.len(),
            sent,
            paragraphs: paragraphs(&item.text),
        });
    }
    out
}

fn current_text(run: &Run, team: Option<&Team>, source: &str) -> Option<String> {
    if source == "@reference" {
        return run.source.as_ref().map(|s| s.text.clone());
    }
    if let Some(rest) = source.strip_prefix("knowledge:") {
        let (role, name) = rest.split_once(':')?;
        let role = team?.roles.iter().find(|r| r.id == role)?;
        let resource = role.knowledge.iter().find(|k| k.name == name)?;
        return Some(resource.text.clone());
    }
    let k = run.index(source).ok()?;
    run.stages[k].output().map(|d| d.content().to_owned())
}

fn current_sha(run: &Run, team: Option<&Team>, source: &str) -> Option<String> {
    current_text(run, team, source).map(|t| sha256_hex(t.as_bytes()))
}

pub(super) fn extract_data(run: &Run, i: usize) -> Result<Value> {
    let step = &run.flow.steps[i];
    let items = materials(run, i);
    let snaps = snapshots(run, i);
    let sources: Vec<Value> = snaps
        .iter()
        .zip(items.iter())
        .map(|(snap, item)| {
            let sent = snap.sent;
            json!({
                "id": snap.id,
                "name": snap.name,
                "sha256": snap.sha256,
                "bytes": snap.bytes,
                "sentBytes": sent,
                "truncated": sent < snap.bytes,
                "text": &item.text[..sent],
                "paragraphs": snap.paragraphs.iter().filter(|p| p[1] <= sent).copied().collect::<Vec<_>>(),
            })
        })
        .collect();
    Ok(json!({
        "goal": run.goal,
        "step": step.name,
        "instruction": step.instruction,
        "sources": sources,
    }))
}

#[derive(Deserialize)]
struct Candidate {
    #[serde(default)]
    text: String,
    #[serde(default)]
    quote: String,
    #[serde(default)]
    source: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    start: Option<usize>,
    #[serde(default)]
    end: Option<usize>,
    #[serde(default)]
    stance: String,
}

#[derive(Deserialize)]
struct Document {
    #[serde(default)]
    points: Vec<Candidate>,
}

fn json_body(raw: &str) -> &str {
    let t = raw.trim();
    let fence = "\u{60}\u{60}\u{60}";
    if let Some(rest) = t.strip_prefix(fence) {
        let rest = rest.strip_prefix("json").unwrap_or(rest);
        return rest.trim().trim_end_matches(fence).trim();
    }
    match (t.find('{'), t.rfind('}')) {
        (Some(a), Some(b)) if a < b => &t[a..=b],
        _ => t,
    }
}

impl Run {
    pub(super) fn source_writing_ready(&self, i: usize) -> bool {
        !enabled(&self.flow.steps[i])
            || (self.source_writing.step == self.flow.steps[i].id && self.source_writing.confirmed)
    }

    pub(super) fn source_extract_needed(&self, i: usize) -> bool {
        let step = &self.flow.steps[i];
        enabled(step)
            && self.source_writing.step == step.id
            && self.stages[i].phase == Phase::Queued
            && !self.cancelled
            && !self.paused
            && step.after.iter().all(|id| {
                self.stages
                    .iter()
                    .any(|s| s.id == *id && s.phase == Phase::Done)
            })
            && self.required_inputs_ready(i)
            && self.agreement_ready(i)
            && !self.source_writing.extracted
            && !self.source_writing.extracting
            && self.source_writing.tries < MAX_TRIES
    }

    pub(super) fn source_begin(&mut self, i: usize) -> Result<()> {
        ensure(enabled(&self.flow.steps[i]), "该步骤未启用资料写作。")?;
        ensure(
            self.source_writing.step == self.flow.steps[i].id,
            "该步骤没有资料要点记录。",
        )?;
        self.source_writing.sources = snapshots(self, i);
        self.source_writing.extracting = true;
        self.source_writing.tries += 1;
        self.log(i, "正在从资料中提取要点");
        Ok(())
    }

    pub(super) fn source_failed(&mut self, i: usize, reason: &str) {
        if self.source_writing.step != self.flow.steps[i].id {
            return;
        }
        self.source_writing.extracting = false;
        self.log(i, format!("资料要点提取失败 · {}", short(reason, 384)));
        if self.source_writing.tries >= MAX_TRIES {
            self.failed(i, "资料要点提取多次失败，请重试。");
        }
    }

    pub(super) fn source_extracted(&mut self, i: usize, body: &str) -> Result<()> {
        ensure(
            enabled(&self.flow.steps[i]) && self.source_writing.step == self.flow.steps[i].id,
            "该步骤没有启用资料写作。",
        )?;
        let doc: Document = serde_json::from_str(json_body(body))
            .map_err(|_| "资料要点没有返回可解析的 JSON。".to_owned())?;
        let snaps = self.source_writing.sources.clone();
        let room = MAX_POINTS.saturating_sub(self.source_writing.user_points.len());
        let mut merged: Vec<Point> = Vec::new();
        let mut seq = 0u32;
        for c in doc.points {
            if merged.len() >= room {
                break;
            }
            let text = c.text.trim().to_owned();
            if !super::text(&text, POINT_LIMIT) {
                continue;
            }
            let stance = match c.stance.trim().to_ascii_lowercase().as_str() {
                "refutes" => Stance::Refutes,
                "supports" => Stance::Supports,
                _ => continue,
            };
            let mut quote = c.quote.trim().to_owned();
            let mut reference = None;
            if let (Some(start), Some(end)) = (c.start, c.end)
                && start < end
                && c.quote.len() <= QUOTE_LIMIT
                && let Some(snap) = snaps
                    .iter()
                    .find(|s| s.id == c.source && s.sha256 == c.version)
                && end <= snap.sent
                && let Some(source_text) = material_text(self, i, &c.source)
                && sha256_hex(source_text.as_bytes()) == snap.sha256
                && let Some(found) = bounded(&source_text, [start, end])
                    .filter(|s| *s == c.quote.as_str() || *s == quote.as_str())
            {
                quote = found.to_owned();
                reference = Some(Reference {
                    source: c.source.clone(),
                    version: c.version.clone(),
                    start,
                    end,
                });
            }
            let pending = reference.is_none();
            let full = reference.as_ref().is_some_and(|r| {
                snaps
                    .iter()
                    .any(|s| s.id == r.source && s.sha256 == r.version && s.sent == s.bytes)
            });
            let found = merged
                .iter_mut()
                .find(|p| p.stance == stance && p.text == text);
            if let Some(p) = found {
                if let Some(r) = &reference
                    && !p.sources.contains(r)
                {
                    p.sources.push(r.clone());
                }
                if p.quote.is_empty() && reference.is_some() && quote.len() <= QUOTE_LIMIT {
                    p.quote = quote;
                }
                p.pending = p.sources.is_empty();
                p.full = p.full || full;
            } else {
                seq += 1;
                merged.push(Point {
                    id: format!("p{seq}"),
                    text,
                    quote: if pending { String::new() } else { quote },
                    stance,
                    sources: reference.into_iter().collect(),
                    chosen: false,
                    pending,
                    full,
                });
            }
        }
        self.source_writing.points = merged;
        self.source_writing.extracted = true;
        self.source_writing.extracting = false;
        self.source_writing.invalid = false;
        self.source_writing.confirmed = false;
        let n = self.source_writing.points.len();
        if n == 0 {
            self.log(i, "未提取到可核实要点，可手动新增无出处观点".to_owned());
        }
        self.log(i, format!("已从资料中提取 {n} 个要点，等待你勾选确认"));
        Ok(())
    }
}
pub(super) fn draft_member(run: &Run, i: usize) -> Result<Value> {
    let mut member = json!(run.role(i)?);
    let snaps = &run.source_writing.sources;
    let points: Vec<Value> = run
        .source_writing
        .points
        .iter()
        .filter(|p| p.chosen)
        .map(|p| {
            let sources: Vec<Value> = p
                .sources
                .iter()
                .map(|r| {
                    let paragraph = snaps
                        .iter()
                        .find(|s| s.id == r.source && s.sha256 == r.version)
                        .and_then(|s| {
                            s.paragraphs
                                .iter()
                                .find(|q| q[0] <= r.start && r.end <= q[1])
                        })
                        .cloned()
                        .unwrap_or([0, 0]);
                    json!({
                        "source": r.source, "version": r.version,
                        "start": r.start, "end": r.end, "paragraph": paragraph,
                    })
                })
                .collect();
            json!({
                "id": p.id, "text": p.text, "quote": p.quote, "stance": p.stance,
                "pending": p.pending, "sources": sources,
            })
        })
        .collect();
    member["knowledge"] = json!(points);
    Ok(member)
}

pub(super) fn user_points(run: &Run) -> Vec<Value> {
    run.source_writing
        .user_points
        .iter()
        .filter(|p| p.chosen)
        .map(|p| json!({"id": p.id, "text": p.text}))
        .collect()
}

#[cfg(test)]
mod tests;
