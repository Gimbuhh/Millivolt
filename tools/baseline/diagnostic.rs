//! Compiled only in the extracted v1.1.0 development reference.
use super::*;
use crate::auto_tune::Stage;
use serde_json::{Value, json};
use std::collections::BTreeMap;

const REVISION: &str = "1aeeeeb2a5ce42647b4f482ed0344b9510eafb2a";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Trace {
    revision: String,
    checkpoint: Checkpoint,
    durations_ms: Vec<u64>,
    warmups: Vec<Option<(u64, bool)>>,
    results: Option<Vec<crate::auto_tune::Recommendation>>,
}

pub(crate) fn capture(job: &Job, durations_ms: Vec<u64>, warmups: Vec<Option<(u64, bool)>>) {
    let Some(path) = std::env::var_os("MILLIVOLT_REFERENCE_TRACE") else {
        return;
    };
    // A resumed search lacks the earlier segment's clock readings.
    if durations_ms.len() != job.saved.history.len() + 2 {
        return;
    }
    let results = match job.decision() {
        Decision::Recommend { results, .. } => Some(results.clone()),
        Decision::KeepStock => None,
        _ => return,
    };
    let trace = Trace {
        revision: REVISION.into(),
        checkpoint: job.saved.clone(),
        durations_ms,
        warmups,
        results,
    };
    let write = || -> std::io::Result<()> {
        let file = std::fs::File::create_new(path)?;
        serde_json::to_writer(file, &trace)?;
        Ok(())
    };
    if let Err(error) = write() {
        tracing::warn!(%error, "Could not save reference trace");
    }
}

fn reason(before: &Search, trial: &Trial, evidence: Evidence) -> &'static str {
    let Evidence::Passed(score) = evidence else {
        return "unstable";
    };
    match trial.stage {
        Stage::Compare | Stage::Confirm if !before.acceptable(trial.goal, score) => "missed goal",
        Stage::Compare if !before.clearly_acceptable(trial.goal, score) => "needs confirmation",
        Stage::Compare | Stage::Confirm => "verified result",
        Stage::TuneMemory if trial.is_bandwidth_only() => "bandwidth baseline",
        Stage::TuneMemory => match before.memory {
            Some((_, best)) if score.slower(best) => "throughput regression",
            Some((_, best)) if score.less_bandwidth(best) => "bandwidth regression",
            Some((_, best)) if !score.more_bandwidth(best) => "insufficient bandwidth gain",
            _ => "bandwidth gain",
        },
        _ => "passed trial",
    }
}

pub fn report(input: &[u8]) -> Result<Value, Box<dyn std::error::Error>> {
    let Trace {
        revision,
        mut checkpoint,
        durations_ms,
        warmups,
        results,
    } = serde_json::from_slice(input)?;
    if revision != REVISION
        || checkpoint.pending.is_some()
        || durations_ms.len() != checkpoint.history.len() + 2
        || warmups.len() != durations_ms.len()
        || warmups
            .iter()
            .zip(&durations_ms)
            .any(|(w, d)| w.is_some_and(|(ms, _)| ms > *d))
        || checkpoint.history.len() > 512
    {
        return Err("unsupported or incomplete trace".into());
    }
    let events = std::mem::take(&mut checkpoint.history);
    let mut search = checkpoint.replay(&checkpoint.device)?;
    let mut stages = BTreeMap::from([
        ("StockBenchmark".to_owned(), durations_ms[0]),
        ("StockScreen".to_owned(), durations_ms[1]),
    ]);
    let mut elapsed = durations_ms[0]
        .checked_add(durations_ms[1])
        .ok_or("time overflow")?;
    let mut first_result = None;
    let mut unstable_ms = 0;
    let mut repeated_trials = 0;
    let mut rows = Vec::new();
    let mut seen = Vec::new();
    for (event, ms) in events.into_iter().zip(&durations_ms[2..]) {
        let Event::Completed(trial, evidence) = &event else {
            return Err("interrupted segment".into());
        };
        let Decision::Test(expected) = search.decision() else {
            return Err("extra trial".into());
        };
        if expected != trial {
            return Err("trial diverges from reference".into());
        }
        elapsed = elapsed.checked_add(*ms).ok_or("time overflow")?;
        *stages.entry(format!("{:?}", trial.stage)).or_default() += ms;
        let settings = (trial.profile.curve.clone(), trial.profile.memory);
        let previous = seen.iter().position(|s| s == &settings).map(|i| i + 1);
        if previous.is_some() {
            repeated_trials += 1;
        }
        if matches!(evidence, Evidence::Unstable) {
            unstable_ms += ms;
        }
        seen.push(settings);
        rows.push(json!({"trial": trial, "evidence": evidence, "ms": ms,
            "warmup": warmups[rows.len()+2].map(|(ms,settled)| json!({"ms":ms,"settled":settled})),
            "first_same_settings": previous, "outcome": reason(&search, trial, *evidence)}));
        checkpoint.history.push(event);
        search = checkpoint.replay(&checkpoint.device)?;
        if !search.results.is_empty() {
            first_result.get_or_insert(elapsed);
        }
    }
    match (search.decision(), &results) {
        (Decision::KeepStock, None) => (),
        (
            Decision::Recommend {
                results: actual, ..
            },
            Some(expected),
        ) if actual == expected => (),
        _ => return Err("final result diverges from reference".into()),
    }
    // Warm-up overlaps stage time. Missing intervals must stay distinguishable
    // from a completed warm-up with zero duration.
    let warmup_ms: u64 = warmups.iter().flatten().map(|(ms, _)| ms).sum();
    let unsettled = warmups
        .iter()
        .flatten()
        .filter(|(_, settled)| !settled)
        .count();
    Ok(
        json!({"revision": revision, "stage_ms": stages, "accounted_ms": elapsed,
        "completed_warmup_ms": warmup_ms, "unsettled_warmups": unsettled,
        "unstable_trial_ms": unstable_ms, "repeated_trials": repeated_trials,
        "distinct_settings": seen.len() - repeated_trials,
        "stock_warmup": warmups[0].map(|(ms,settled)| json!({"ms":ms,"settled":settled})),
        "first_verified_ms": first_result, "trials": rows, "results": results}),
    )
}
