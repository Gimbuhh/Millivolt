//! Offline policy adapter. Only measured inputs cross this boundary.
use millivolt_bench_engine::auto_tune::{Decision, Evidence, Score, Search};
use millivolt_shared::{
    CurveSpec, MemorySpec, ReferenceCurveDocument, StockCurvePoint, TuningProfile, validate_profile,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};

#[derive(Deserialize)]
struct Start {
    reference: Option<ReferenceCurveDocument>,
    hint: Option<u32>,
    memory_hint: Option<i32>,
    /// Replay with the rules of checkpoints written before v1.2.0 (parity with v1.1.0).
    #[serde(default)]
    legacy: bool,
    anchors: Vec<[u32; 2]>,
    screen: Score,
    stock: Score,
    clock: u32,
    limit: Option<i32>,
}

fn point(p: &TuningProfile, input: &Start) -> Result<Value, String> {
    validate_profile(p, None).map_err(|e| format!("{e:?}"))?;
    let (max_mv, mhz) = match p.curve {
        CurveSpec::Custom {
            max_mv,
            mhz_at_max: Some(mhz),
        }
        | CurveSpec::AdaptiveV1 {
            max_mv,
            mhz_at_max: mhz,
            ..
        } => (max_mv, mhz),
        _ => return Err("unsupported curve".into()),
    };
    let mem = match p.memory {
        MemorySpec::Stock => 0,
        MemorySpec::OffsetMhz(n) => n,
        _ => return Err("unsupported memory".into()),
    };
    if !input.reference.as_ref().map_or_else(
        || input.anchors.iter().any(|a| a[0] == max_mv),
        |r| r.curve.iter().any(|p| p.mv == max_mv),
    ) || !(0..=input.limit.unwrap_or(0)).contains(&mem)
    {
        return Err("outside device limits".into());
    }
    Ok(json!([max_mv, mhz, mem]))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut lines = io::stdin().lock().lines();
    let mut output = io::stdout().lock();
    while let Some(line) = lines.next() {
        let input: Start = serde_json::from_str(&line?)?;
        let mut reference: ReferenceCurveDocument = serde_json::from_str("{}")?;
        reference.curve = input
            .anchors
            .iter()
            .map(|&[mv, mhz]| StockCurvePoint { mv, mhz })
            .collect();
        let mut search = if let Some(table) = &input.reference {
            match Search::adaptive(
                table,
                input.screen,
                input.stock,
                input.clock,
                input.limit,
                &millivolt_bench_engine::auto_tune::Goal::ALL,
                input.hint,
            ) {
                Ok(search) => search.with_memory_hint(input.memory_hint),
                Err(millivolt_bench_engine::auto_tune::SearchError::InvalidCurve) => {
                    writeln!(output, "{}", json!({"status":"stock","picks":[]}))?;
                    output.flush()?;
                    continue;
                }
                Err(e) => return Err(e.into()),
            }
        } else {
            Search::start(
                &reference,
                input.screen,
                input.stock,
                input.clock,
                input.limit,
            )
            .map(|s| if input.legacy { s.legacy() } else { s })?
        };
        loop {
            let msg = match search.decision() {
                Decision::Test(t) => {
                    json!({"stage":t.stage,"goal":t.goal,"point":point(&t.profile,&input)?,
                    "seconds":t.stress_seconds(),"settle_early":t.settle_early,
                    "bandwidth":t.measures_bandwidth() && (!input.legacy || t.stage == millivolt_bench_engine::auto_tune::Stage::TuneMemory)})
                }
                Decision::Recommend { results, .. } => {
                    let mut picks = Vec::new();
                    for r in results {
                        picks.push(json!({"goals":r.goals,"point":point(&r.profile,&input)?,"measured":r.measured}));
                    }
                    json!({"status":"finished","picks":picks})
                }
                Decision::Interrupted => json!({"status":"inconclusive","picks":[]}),
                Decision::KeepStock => json!({"status":"stock","picks":[]}),
            };
            writeln!(output, "{msg}")?;
            output.flush()?;
            let Decision::Test(trial) = search.decision().clone() else {
                break;
            };
            let evidence: Evidence =
                serde_json::from_str(&lines.next().ok_or("missing evidence")??)?;
            search.advance(&trial, evidence)?;
        }
    }
    Ok(())
}
