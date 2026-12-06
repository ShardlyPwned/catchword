use catchword::engine::search::{Engine, SearchOptions};
use serde_json::Value;
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::Path;
use std::time::Instant;

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 5 {
        eprintln!("usage: catchword-bench <index_dir> <queries.jsonl> <limit> <warmup>");
        std::process::exit(2);
    }
    let index = Path::new(&args[1]);
    let queries_path = Path::new(&args[2]);
    let limit: usize = args[3].parse()?;
    let warmup: usize = args[4].parse()?;

    let engine = Engine::open(index)?;
    let f = File::open(queries_path)?;
    let reader = BufReader::new(f);
    let mut queries = Vec::new();
    for line in reader.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let value: Value = serde_json::from_str(&line)?;
        let cat = value
            .get("cat")
            .and_then(Value::as_str)
            .unwrap_or("title")
            .to_string();
        let q = value
            .get("q")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        queries.push((cat, q));
    }

    for (cat, q) in queries.iter().take(warmup) {
        let _ = run_query(&engine, cat, q, limit)?;
    }

    let stdout = std::io::stdout();
    let mut out = BufWriter::new(stdout.lock());
    for (cat, q) in queries.iter().skip(warmup) {
        let started = Instant::now();
        let hits = run_query(&engine, cat, q, limit)?;
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        writeln!(
            out,
            "{}",
            serde_json::json!({"cat": cat, "ms": ms, "hits": hits})
        )?;
    }
    out.flush()?;
    Ok(())
}

fn run_query(engine: &Engine, cat: &str, value: &str, limit: usize) -> anyhow::Result<usize> {
    let query = if cat == "exact_id" {
        format!("id:{value}")
    } else {
        format!("title:{value}")
    };
    let resp = engine.search(
        &query,
        &SearchOptions {
            limit,
            with_records: false,
        },
    )?;
    Ok(resp.returned)
}
