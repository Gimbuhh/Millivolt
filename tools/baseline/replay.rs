use millivolt_bench_engine::auto_tune::recovery::diagnostic::report;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args_os().nth(1).ok_or("expected a trace path")?;
    let input = std::fs::read(path)?;
    println!("{}", serde_json::to_string_pretty(&report(&input)?)?);
    Ok(())
}
