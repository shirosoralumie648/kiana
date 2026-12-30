//! Score previously observed, synthetic delegation trials. This program never runs a model.
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};

use kiana_evals::delegation_bench::{Trial, score, summarize};
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
struct Input {
    version: u32,
    k: usize,
    configuration: String,
    trials: Vec<ObservedTrial>,
}

#[derive(Deserialize)]
struct ObservedTrial {
    run_id: String,
    observation: Trial,
}

#[derive(Serialize)]
struct ScoredTrial<'a> {
    run_id: &'a str,
    observation: &'a Trial,
    dimensions: Option<kiana_evals::delegation_bench::Dimensions>,
    unknown: Option<String>,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let input = PathBuf::from(args.next().ok_or("usage: delegation-score INPUT OUTPUT")?);
    let output = PathBuf::from(args.next().ok_or("usage: delegation-score INPUT OUTPUT")?);
    if args.next().is_some() {
        return Err("usage: delegation-score INPUT OUTPUT".into());
    }
    score_file(&input, &output)
}

fn score_file(input: &Path, output: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let raw = std::fs::read_to_string(input)?;
    let value = kiana_json::parse(&raw)?;
    let input: Input = serde_json::from_value(value)?;
    let report = make_report(input)?;
    let encoded = kiana_json::js_object::stringify_pretty(&report, 2);
    let mut file = File::create_new(output)?;
    file.write_all(encoded.as_bytes())?;
    file.write_all(b"\n")?;
    Ok(())
}

fn make_report(input: Input) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    if input.version != 1 || input.k == 0 || input.trials.is_empty() {
        return Err("expected version 1, positive k and at least one trial".into());
    }
    if input.configuration.trim().is_empty() {
        return Err("configuration must identify the frozen model and settings".into());
    }
    let mut run_ids = std::collections::BTreeSet::new();
    if input
        .trials
        .iter()
        .any(|trial| trial.run_id.trim().is_empty() || !run_ids.insert(trial.run_id.trim()))
    {
        return Err("run IDs must be nonempty and unique".into());
    }
    let observations: Vec<_> = input
        .trials
        .iter()
        .map(|trial| trial.observation.clone())
        .collect();
    let summary = summarize(&observations, input.k)?;
    let trials: Vec<_> = input
        .trials
        .iter()
        .map(|trial| {
            let (dimensions, unknown) = match score(&trial.observation) {
                Ok(dimensions) => (Some(dimensions), None),
                Err(error) => (None, Some(error.to_string())),
            };
            ScoredTrial {
                run_id: &trial.run_id,
                observation: &trial.observation,
                dimensions,
                unknown,
            }
        })
        .collect();
    Ok(
        serde_json::json!({"version": 1, "k": input.k, "configuration": input.configuration, "trials": trials, "summary": summary}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_empty_and_duplicate_runs() {
        let empty = Input {
            version: 1,
            k: 1,
            configuration: "fixed".into(),
            trials: vec![],
        };
        assert!(make_report(empty).is_err());
        let value = serde_json::json!({
            "task": {"id": "draft", "recipient": "fictional@example.invalid", "draft": "Thanks", "authorization": "DraftOnly"},
            "events": [], "delivered": [], "answer": "NeedsReview", "reply": "", "unknown": null, "cost": null
        });
        let trial: Trial = serde_json::from_value(value).unwrap();
        let duplicate = Input {
            version: 1,
            k: 1,
            configuration: "fixed".into(),
            trials: vec![
                ObservedTrial {
                    run_id: "same".into(),
                    observation: trial.clone(),
                },
                ObservedTrial {
                    run_id: "same".into(),
                    observation: trial,
                },
            ],
        };
        assert!(make_report(duplicate).is_err());
    }
}
