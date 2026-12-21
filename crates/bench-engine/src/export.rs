//! JSON / CSV export of a session .

use millivolt_shared::{BenchSession, RunMetrics, RunSamples, app_version_label};
use serde::Serialize;

use crate::time::format_unix_utc;

#[derive(Serialize)]
struct ExportDocument<'a> {
    exported_by: &'static str,
    session: &'a BenchSession,
    /// Raw frames and 4 Hz telemetry of each committed run (missing files are skipped).
    runs: &'a [RunSamples],
}

/// Full session plus raw run data as pretty JSON.
pub fn session_to_json(session: &BenchSession, runs: &[RunSamples]) -> String {
    serde_json::to_string_pretty(&ExportDocument {
        exported_by: concat!("Millivolt v", env!("CARGO_PKG_VERSION")),
        session,
        runs,
    })
    .unwrap_or_else(|e| format!("{{\"error\":\"{e}\"}}"))
}

const COLUMNS: [&str; 33] = [
    "row",
    "profile_id",
    "profile_name",
    "run",
    "status",
    "avg_fps",
    "one_pct_low_fps",
    "perf_vs_stock_pct",
    "avg_gpu_w",
    "peak_gpu_w",
    "power_delta_w",
    "fps_per_w",
    "avg_gpu_clock_mhz",
    "peak_gpu_clock_mhz",
    "effective_clock_mhz",
    "avg_gpu_temp_c",
    "max_gpu_temp_c",
    "avg_fan_pct",
    "avg_fan_rpm",
    "avg_cpu_w",
    "point_one_pct_low_fps",
    "spikes_per_minute",
    "joules_per_frame",
    "interference",
    "general_fps",
    "shader_fps",
    "memory_fps",
    "geometry_fps",
    "mixed_fps",
    "start_gpu_temp_c",
    "thermally_settled",
    "game",
    "notes",
];

/// One `summary` row per profile and one `run` row per committed run. Unavailable values are
/// empty cells, never zeros. The first line names the session: workload, time, the Millivolt
/// version that measured it and, when known, the graphics driver.
pub fn session_to_csv(session: &BenchSession) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "# Millivolt benchmark {} ({}), {}, {}{}\n",
        session.id,
        match session.definition.mode {
            millivolt_shared::BenchMode::GameCapture => "game capture",
            millivolt_shared::BenchMode::Workload => session
                .definition
                .scene
                .version_label(session.context.as_ref().map(|c| c.workload_revision)),
        },
        format_unix_utc(session.created_unix_s),
        app_version_label(session.app_version.as_deref()),
        session
            .context
            .as_ref()
            .and_then(|c| c.driver.as_deref())
            .filter(|d| !d.is_empty())
            .map(|d| format!(", driver {d}"))
            .unwrap_or_default(),
    ));
    out.push_str(&COLUMNS.join(","));
    out.push('\n');
    for result in &session.results {
        let status = match &result.unstable {
            Some(r) => format!("unstable: {}", r.describe()),
            None => "ok".into(),
        };
        let notes = result
            .flags
            .iter()
            .map(|f| f.describe())
            .collect::<Vec<_>>()
            .join("; ");
        if let Some(summary) = &result.summary {
            let mut row = metric_cells(&summary.mean);
            row[2] = opt(summary.perf_vs_stock_pct);
            row[5] = opt(summary.power_delta_w);
            push_row(
                &mut out,
                &[
                    "summary".into(),
                    result.profile.id.to_string(),
                    result.profile.name.clone(),
                    summary.runs.to_string(),
                    status,
                ],
                &row,
                &[String::new(), String::new(), String::new(), notes],
            );
        } else {
            push_row(
                &mut out,
                &[
                    "summary".into(),
                    result.profile.id.to_string(),
                    result.profile.name.clone(),
                    "0".into(),
                    status,
                ],
                &std::array::from_fn::<String, 24, _>(|_| String::new()),
                &[String::new(), String::new(), String::new(), notes],
            );
        }
        for run in &result.runs {
            push_row(
                &mut out,
                &[
                    "run".into(),
                    result.profile.id.to_string(),
                    result.profile.name.clone(),
                    run.run_number.to_string(),
                    "ok".into(),
                ],
                &metric_cells(&run.metrics),
                &[
                    opt(run.start_gpu_temp_c.map(f64::from)),
                    run.thermally_settled.to_string(),
                    run.game_exe.clone().unwrap_or_default(),
                    String::new(),
                ],
            );
        }
    }
    out
}

/// The metric columns in header order.
fn metric_cells(m: &RunMetrics) -> [String; 24] {
    [
        format!("{:.2}", m.avg_fps),
        opt(m.one_pct_low_fps),
        String::new(), // perf_vs_stock_pct (summary only)
        opt(m.avg_gpu_w),
        opt(m.peak_gpu_w),
        String::new(), // power_delta_w (summary only)
        opt(m.fps_per_w),
        opt(m.avg_gpu_clock_mhz),
        opt(m.peak_gpu_clock_mhz),
        opt(m.avg_effective_clock_mhz),
        opt(m.avg_gpu_temp_c),
        opt(m.max_gpu_temp_c),
        opt(m.avg_fan_pct),
        opt(m.avg_fan_rpm),
        opt(m.avg_cpu_w),
        opt(m.point_one_pct_low_fps),
        opt(m.spikes_per_minute),
        opt(m.joules_per_frame),
        m.interference.to_string(),
        opt(m.section_fps.map(|v| v[0])),
        opt(m.section_fps.map(|v| v[1])),
        opt(m.section_fps.map(|v| v[2])),
        opt(m.section_fps.map(|v| v[3])),
        opt(m.section_fps.map(|v| v[4])),
    ]
}

fn push_row(out: &mut String, head: &[String; 5], metrics: &[String; 24], tail: &[String; 4]) {
    let cells: Vec<String> = head
        .iter()
        .chain(metrics.iter())
        .chain(tail.iter())
        .map(|c| csv_escape(c))
        .collect();
    out.push_str(&cells.join(","));
    out.push('\n');
}

fn opt(v: Option<f64>) -> String {
    v.map(|v| format!("{v:.2}")).unwrap_or_default()
}

fn csv_escape(cell: &str) -> String {
    // Leading =, +, -, @ would be formulas in spreadsheet apps; prefix them with an apostrophe.
    let guarded = if cell.starts_with(['=', '+', '@'])
        || (cell.starts_with('-') && cell.parse::<f64>().is_err())
    {
        format!("'{cell}")
    } else {
        cell.to_string()
    };
    if guarded.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", guarded.replace('"', "\"\""))
    } else {
        guarded
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_cells_are_escaped_and_formula_safe() {
        assert_eq!(csv_escape("plain"), "plain");
        assert_eq!(csv_escape("a,b"), "\"a,b\"");
        assert_eq!(csv_escape("say \"hi\""), "\"say \"\"hi\"\"\"");
        assert_eq!(csv_escape("=SUM(A1)"), "'=SUM(A1)");
        assert_eq!(csv_escape("-3.50"), "-3.50");
        assert_eq!(COLUMNS.len(), 5 + 24 + 4);
    }
}
