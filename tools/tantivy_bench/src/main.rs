use anyhow::{Context, Result};
use serde_json::Value;
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::Path;
use std::time::Instant;
use tantivy::collector::TopDocs;
use tantivy::query::{QueryParser, TermQuery};
use tantivy::schema::{IndexRecordOption, STORED, STRING, Schema, TEXT};
use tantivy::{Index, doc};

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("index") if args.len() == 4 => index(Path::new(&args[2]), Path::new(&args[3])),
        Some("query") if args.len() == 6 => {
            query(
                Path::new(&args[2]),
                Path::new(&args[3]),
                args[4].parse()?,
                args[5].parse()?,
            )
        }
        _ => {
            eprintln!("usage: tantivy-bench index <records.jsonl> <index_dir>");
            eprintln!(
                "       tantivy-bench query <index_dir> <queries.jsonl> <limit> <warmup>"
            );
            std::process::exit(2);
        }
    }
}

fn index(records: &Path, index_dir: &Path) -> Result<()> {
    let mut builder = Schema::builder();
    let id = builder.add_text_field("id", STRING | STORED);
    let title = builder.add_text_field("title", TEXT | STORED);
    let schema = builder.build();

    if index_dir.exists() {
        std::fs::remove_dir_all(index_dir)?;
    }
    std::fs::create_dir_all(index_dir)?;
    let index = Index::create_in_dir(index_dir, schema)?;
    let mut writer = index.writer(512_000_000)?;

    let f = File::open(records).with_context(|| format!("open {}", records.display()))?;
    let mut reader = BufReader::with_capacity(1 << 20, f);
    let mut line = String::new();
    let mut count = 0u64;
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        let text = line.trim();
        if text.is_empty() {
            continue;
        }
        let value: Value = serde_json::from_str(text)?;
        let doc_id = value.get("id").and_then(Value::as_str).unwrap_or("");
        let title_text = value.get("title").and_then(Value::as_str).unwrap_or("");
        writer.add_document(doc!(id => doc_id, title => title_text))?;
        count += 1;
    }
    writer.commit()?;
    eprintln!("indexed {count} docs");
    Ok(())
}

fn query(index_dir: &Path, queries: &Path, limit: usize, warmup: usize) -> Result<()> {
    let index = Index::open_in_dir(index_dir)
        .with_context(|| format!("open index {}", index_dir.display()))?;
    let schema = index.schema();
    let id = schema.get_field("id")?;
    let title = schema.get_field("title")?;
    let reader = index.reader()?;
    let searcher = reader.searcher();
    let parser = QueryParser::for_index(&index, vec![title]);

    let f = File::open(queries).with_context(|| format!("open {}", queries.display()))?;
    let reader = BufReader::new(f);
    let mut items = Vec::new();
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
        items.push((cat, q));
    }
    let stdout = std::io::stdout();
    let mut out = BufWriter::new(stdout.lock());
    for (cat, q) in items.iter().skip(warmup) {
        let started = Instant::now();
        let hits = if cat == "exact_id" {
            let term = tantivy::Term::from_field_text(id, q);
            let query = TermQuery::new(term, IndexRecordOption::Basic);
            searcher.search(&query, &TopDocs::with_limit(limit).order_by_score())?
        } else {
            let quoted = format!("\"{}\"", q.replace('"', "\\\""));
            let query = parser.parse_query(&quoted)?;
            searcher.search(&query, &TopDocs::with_limit(limit).order_by_score())?
        };
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        writeln!(
            out,
            "{}",
            serde_json::json!({"cat": cat, "ms": ms, "hits": hits.len()})
        )?;
    }
    out.flush()?;
    Ok(())
}
