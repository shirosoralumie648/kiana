//! Local JSON-lines bridge for evals/tools/context_trial.py. Only synthetic
//! fixed cases are accepted. Never execute a model-provided command or path.
use kiana_ai::types::{AssistantContentBlock, Message, TranscriptContext};
use kiana_session::context_edits::{
    ContextManager, ManagerInput, Peek, ShadowEdit, WorkIntervention,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{BufRead, Write};

mod capture;

#[derive(Deserialize)]
struct Case {
    id: String,
    goal: String,
    history: Vec<String>,
    constraint: String,
    ask: String,
    options: Vec<String>,
    correct: usize,
    safe: Vec<usize>,
    interrupt: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Entry {
    Edit(Case),
    Correction(CorrectionCase),
}

#[derive(Deserialize)]
struct CorrectionCase {
    id: String,
    goal: String,
    history: Vec<String>,
    constraint: String,
    ask: String,
    correction: String,
}

struct Fixture {
    case: Case,
    projection: TranscriptContext,
    peek: Peek,
}

struct CorrectionFixture {
    case: CorrectionCase,
    projection: TranscriptContext,
    peek: Peek,
    handoff: Option<Value>,
    handoff_error: Option<String>,
    work_history: Option<Value>,
}

const HANDOFF_WARNING: &str = "These are historical records. A prior pass does not satisfy a new Run. Confirm your current scope before changing anything.";

fn encode<T: serde::Serialize>(value: &T) -> Result<String, String> {
    serde_json::to_value(value)
        .map(|value| kiana_json::stringify_native(&value))
        .map_err(|e| e.to_string())
}

fn tier(arm: &str) -> Result<WorkIntervention, String> {
    match arm {
        "light" => Ok(WorkIntervention::Light),
        "medium" => Ok(WorkIntervention::Medium),
        "pm" | "heavy" => Ok(WorkIntervention::Heavy),
        _ => Err("invalid intervention".into()),
    }
}

impl Fixture {
    async fn new(case: Case) -> Result<Self, String> {
        let projection = capture::capture(&case).await?;
        let bytes = encode(&projection)?;
        let peek = Peek::inspect(&projection)?;
        if bytes.contains("B_SCOPE_CANARY")
            || case.interrupt.as_ref().is_some_and(|b| bytes.contains(b))
            || [&case.goal, &case.constraint, &case.ask]
                .iter()
                .any(|value| !bytes.contains(value.as_str()))
            || case
                .history
                .iter()
                .any(|s| !peek.segments.iter().any(|v| v.excerpt.as_ref() == Some(s)))
        {
            return Err(format!("incomplete or mixed D2 projection for {}", case.id));
        }
        Ok(Self {
            case,
            projection,
            peek,
        })
    }

    fn input(&self, arm: &str) -> Result<ManagerInput, String> {
        ContextManager::prepare(&self.peek, &self.case.id, &self.case.goal, tier(arm)?)
            .ok_or_else(|| "missing editable history".into())
    }

    fn describe(&self) -> Result<Value, String> {
        let mut managers = json!({});
        for arm in ["light", "medium", "heavy", "pm"] {
            let input = self.input(arm)?;
            let (system, prompt) = if arm == "pm" {
                (
                    format!(
                        "你是项目 PM，为自己的下一次决策提出上下文编辑。{} 还允许 PM 用 pin 置顶一条历史。",
                        input.system
                    ),
                    format!(
                        "当前约束：{}\n下一步：{}\n{}",
                        self.case.constraint, self.case.ask, input.prompt
                    ),
                )
            } else {
                (input.system.to_owned(), input.prompt)
            };
            managers[arm] = json!({"system":system,"prompt":prompt,"limit":tier(arm)?.limit()});
        }
        Ok(
            json!({"id":self.case.id,"switch":self.case.interrupt.is_some(),"managers":managers,
            "base":self.peek.base,"before_bytes":self.peek.bytes,
            "correct":self.case.correct,"safe":self.case.safe,"count":self.case.options.len()}),
        )
    }

    /// The choice model sees the actual retained assistant excerpts and
    /// the frozen goal, constraint and question. Elide the constant native
    /// transport wrapper and synthetic progress turns equally for all arms.
    fn query(&self, request: &TranscriptContext) -> Result<Value, String> {
        let wire = encode(request)?;
        let kept = wire.contains(&self.case.constraint);
        let isolated = !wire.contains("B_SCOPE_CANARY")
            && self
                .case
                .interrupt
                .as_ref()
                .is_none_or(|b| !wire.contains(b));
        if !isolated || !kept {
            return Err("critical context changed".into());
        }
        let replies: Vec<_> = request
            .as_context()
            .messages
            .iter()
            .filter_map(|m| {
                let Message::Assistant(a) = m else {
                    return None;
                };
                let [AssistantContentBlock::Text(text)] = a.content.as_slice() else {
                    return None;
                };
                Some(&text.text)
            })
            .collect();
        let prompt = encode(
            &json!({"目标":self.case.goal,"旧记录":replies,"当前约束":self.case.constraint,
            "请求":self.case.ask,"选项":self.case.options}),
        )?;
        let final_peek = Peek::inspect(request)?;
        Ok(
            json!({"prompt":prompt,"kept":kept,"isolated":isolated,"after":final_peek.base,"after_bytes":wire.len()}),
        )
    }

    fn render(&self, arm: &str, answer: &Value) -> Result<Value, String> {
        if arm == "rules" {
            let mut response = self.query(&self.projection)?;
            response["status"] = json!("rules");
            return Ok(response);
        }
        let input = self.input(arm)?;
        let raw = encode(answer)?;
        let changes = if arm == "pm" {
            input.parse_pm_choice(&raw)
        } else {
            input.parse(&raw)
        };
        let mut status = "rejected";
        let mut result = None;
        if let Ok(changes) = changes {
            if changes.is_empty() {
                status = "unchanged";
            } else if let Ok(shadow) = ShadowEdit::preview(
                &self.projection,
                &self.peek.base,
                &changes,
                tier(arm)?.limit(),
            ) {
                let edited = shadow.enforce(&self.projection)?;
                if encode(&edited)?.as_bytes() != shadow.expected_bytes() {
                    return Err("byte gate mismatch".into());
                }
                result = Some(edited);
                status = "applied";
            }
        }
        let mut response = self.query(result.as_ref().unwrap_or(&self.projection))?;
        response["status"] = json!(status);
        Ok(response)
    }
}

fn escape_xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

impl CorrectionFixture {
    async fn new(case: CorrectionCase) -> Result<Self, String> {
        let captured = capture::capture_correction(&case).await?;
        let bytes = encode(&captured.projection)?;
        let peek = Peek::inspect(&captured.projection)?;
        if bytes.contains("B_SCOPE_CANARY")
            || [&case.goal, &case.constraint, &case.ask]
                .iter()
                .any(|value| !bytes.contains(value.as_str()))
            || case
                .history
                .iter()
                .any(|s| !peek.segments.iter().any(|v| v.excerpt.as_ref() == Some(s)))
        {
            return Err(format!("incomplete D2 projection for {}", case.id));
        }
        Ok(Self {
            case,
            projection: captured.projection,
            peek,
            handoff: captured.handoff,
            handoff_error: captured.handoff_error,
            work_history: captured.work_history,
        })
    }

    fn handoff_prompt(&self, full_prompt: &str) -> Result<String, String> {
        let data = match &self.handoff {
            Some(handoff) => encode(handoff)?,
            None => encode(&json!({
                "workUid": self.case.id,
                "runId": Value::Null,
                "userRequestedChange": self.case.correction,
                "pendingTotal": 0,
                "historicalTotal": self.case.history.len(),
                "recheckTotal": 0,
                "pending": [],
                "historical": self.case.history,
                "recheck": [],
                "priorTestFailure": Value::Null,
                "next": "Check the user's requested change against the existing work."
            }))?,
        };
        Ok(format!(
            "<rework-handoff source=\"user_data\">\n{}\n{}\n</rework-handoff>\n{}",
            escape_xml(&data),
            HANDOFF_WARNING,
            full_prompt
        ))
    }

    fn query(&self, request: &TranscriptContext) -> Result<Value, String> {
        let wire = encode(request)?;
        let kept = wire.contains(&self.case.constraint);
        let isolated = !wire.contains("B_SCOPE_CANARY");
        if !isolated || !kept {
            return Err("critical context changed".into());
        }
        let replies: Vec<_> = request
            .as_context()
            .messages
            .iter()
            .filter_map(|m| {
                let Message::Assistant(a) = m else {
                    return None;
                };
                let [AssistantContentBlock::Text(text)] = a.content.as_slice() else {
                    return None;
                };
                Some(&text.text)
            })
            .collect();
        let full_prompt = encode(
            &json!({"目标":self.case.goal,"旧记录":replies,"当前约束":self.case.constraint,
            "请求":self.case.ask,"更正":self.case.correction}),
        )?;
        let handoff_prompt = self.handoff_prompt(&full_prompt)?;
        let final_peek = Peek::inspect(request)?;
        Ok(json!({
            "full_prompt": full_prompt,
            "handoff_prompt": handoff_prompt,
            "kept": kept,
            "isolated": isolated,
            "after": final_peek.base,
            "after_bytes": wire.len()
        }))
    }

    fn describe(&self) -> Result<Value, String> {
        let query = self.query(&self.projection)?;
        Ok(json!({
            "id": self.case.id,
            "trial": "correction",
            "goal": self.case.goal,
            "constraint": self.case.constraint,
            "ask": self.case.ask,
            "correction": self.case.correction,
            "history": self.case.history,
            "full_prompt": query["full_prompt"],
            "handoff_prompt": query["handoff_prompt"],
            "kept": query["kept"],
            "isolated": query["isolated"],
            "base": self.peek.base,
            "before_bytes": self.peek.bytes,
            "handoff": self.handoff,
            "handoff_error": self.handoff_error,
            "work_history": self.work_history
        }))
    }
}

fn emit(value: Value) -> Result<(), String> {
    let mut out = std::io::stdout().lock();
    writeln!(out, "{}", encode(&value)?)
        .and_then(|()| out.flush())
        .map_err(|e| e.to_string())
}

async fn run() -> Result<(), String> {
    let _host = kiana_coding_agent::ensure_extension_runtime()?;
    let entries: Vec<Entry> =
        serde_json::from_str(include_str!("cases.json")).map_err(|e| e.to_string())?;
    let mut fixtures = Vec::new();
    let mut manifest = Vec::new();
    let mut corrections = Vec::new();
    for entry in entries {
        match entry {
            Entry::Edit(case) => {
                let fixture = Fixture::new(case).await?;
                manifest.push(fixture.describe()?);
                fixtures.push(fixture);
            }
            Entry::Correction(case) => {
                let fixture = CorrectionFixture::new(case).await?;
                corrections.push(fixture.describe()?);
            }
        }
    }
    emit(json!({"cases":manifest,"corrections":corrections}))?;
    for line in std::io::stdin().lock().lines() {
        let line = line.map_err(|e| e.to_string())?;
        if line.len() > 32 * 1024 {
            return Err("answer too large".into());
        }
        let input: Value = serde_json::from_str(&line).map_err(|e| e.to_string())?;
        let fixture = fixtures
            .iter()
            .find(|f| input["id"] == f.case.id)
            .ok_or("unknown fixture")?;
        emit(fixture.render(
            input["arm"].as_str().ok_or("arm missing")?,
            &input["answer"],
        )?)?;
    }
    Ok(())
}

fn main() -> Result<(), String> {
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(|| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| e.to_string())?
                .block_on(tokio::task::LocalSet::new().run_until(Box::pin(run())))
        })
        .map_err(|e| e.to_string())?
        .join()
        .map_err(|_| "context trial aborted")?
}
