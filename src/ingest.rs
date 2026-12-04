use crate::model::ReadStats;
use crate::sources::{Event, read_source};
use crate::util::{ensure_dir_700, human_bytes};
use anyhow::Result;
use comfy_table::{Cell, Table, presets::UTF8_FULL};
use indicatif::{ProgressBar, ProgressStyle};
use rustc_hash::FxHashMap;
use serde::Serialize;
use serde_json::json;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::time::Instant;

pub struct IngestOptions {
    pub paths: Vec<PathBuf>,
    pub out_dir: PathBuf,
    pub dedup: bool,
    pub json: bool,
    pub quiet: bool,
}

#[derive(Serialize)]
struct FileStats {
    path: String,
    format: String,
    records: u64,
    rejects: u64,
    bytes: u64,
}

#[derive(Serialize)]
struct Stats {
    records_read: u64,
    records_accepted: u64,
    duplicates: u64,
    rejects: u64,
    duration_ms: u128,
    records_per_second: f64,
    files: Vec<FileStats>,
}

pub fn run(opts: IngestOptions) -> Result<()> {
    ensure_dir_700(&opts.out_dir)?;
    let records_path = opts.out_dir.join("records.jsonl");
    let rejects_path = opts.out_dir.join("rejects.jsonl");
    let duplicates_path = opts.out_dir.join("duplicates.jsonl");

    let records_file = File::create(&records_path)?;
    let rejects_file = File::create(&rejects_path)?;
    let duplicates_file = File::create(&duplicates_path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for p in [&records_path, &rejects_path, &duplicates_path] {
            fs::set_permissions(p, fs::Permissions::from_mode(0o600))?;
        }
    }
    let mut records = BufWriter::with_capacity(4 << 20, records_file);
    let mut rejects = BufWriter::with_capacity(1 << 20, rejects_file);
    let mut duplicates = BufWriter::with_capacity(1 << 20, duplicates_file);

    let started = Instant::now();
    let mut files = Vec::new();
    let mut read = 0u64;
    let mut accepted = 0u64;
    let mut duplicate_count = 0u64;
    let mut reject_count = 0u64;
    let mut next_id = 0u64;
    let mut seen: FxHashMap<String, u64> = FxHashMap::default();
    let progress = if opts.quiet {
        ProgressBar::hidden()
    } else {
        let pb = ProgressBar::new_spinner();
        pb.set_style(
            ProgressStyle::with_template("{spinner:.cyan} {msg} [{elapsed_precise}]")
                .unwrap()
                .tick_strings(&["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"]),
        );
        pb.enable_steady_tick(std::time::Duration::from_millis(120));
        pb
    };

    for path in &opts.paths {
        progress.set_message(format!("ingest {}", path.display()));
        let (
            kind,
            ReadStats {
                records: n,
                rejects: r,
                bytes,
            },
        ) = read_source(path, &mut |event| {
            match event {
                Event::Record(mut record) => {
                    read += 1;
                    record.compute_hash();
                    if opts.dedup {
                        if seen.contains_key(&record.content_hash) {
                            duplicate_count += 1;
                            serde_json::to_writer(
                                &mut duplicates,
                                &json!({
                                    "content_hash": record.content_hash,
                                    "source_file": record.source_file,
                                    "source_record": record.source_record,
                                }),
                            )?;
                            duplicates.write_all(b"\n")?;
                            return Ok(());
                        }
                        seen.insert(record.content_hash.clone(), next_id);
                    }
                    record.doc_id = next_id;
                    next_id += 1;
                    serde_json::to_writer(&mut records, &record)?;
                    records.write_all(b"\n")?;
                    accepted += 1;
                    if accepted % 10_000 == 0 {
                        progress.set_message(format!("{accepted} records accepted"));
                    }
                }
                Event::Reject(reject) => {
                    reject_count += 1;
                    serde_json::to_writer(&mut rejects, &reject)?;
                    rejects.write_all(b"\n")?;
                }
            }
            Ok(())
        })?;
        files.push(FileStats {
            path: path.to_string_lossy().to_string(),
            format: kind.as_str().to_string(),
            records: n,
            rejects: r,
            bytes,
        });
    }

    records.flush()?;
    rejects.flush()?;
    duplicates.flush()?;
    progress.finish_and_clear();
    let elapsed = started.elapsed();
    let stats = Stats {
        records_read: read,
        records_accepted: accepted,
        duplicates: duplicate_count,
        rejects: reject_count,
        duration_ms: elapsed.as_millis(),
        records_per_second: read as f64 / elapsed.as_secs_f64().max(1e-9),
        files,
    };
    fs::write(
        opts.out_dir.join("ingest-stats.json"),
        serde_json::to_vec_pretty(&stats)?,
    )?;
    if opts.json {
        println!("{}", serde_json::to_string_pretty(&stats)?);
    } else {
        println!(
            "{} records read, {} accepted, {} duplicates, {} rejects in {:.1}s ({:.0} rec/s)",
            stats.records_read,
            stats.records_accepted,
            stats.duplicates,
            stats.rejects,
            stats.duration_ms as f64 / 1000.0,
            stats.records_per_second
        );
        println!(
            "output {:.2} MiB",
            fs::metadata(&records_path).map(|m| m.len()).unwrap_or(0) as f64 / (1 << 20) as f64
        );
        let mut table = Table::new();
        table.load_preset(UTF8_FULL);
        table.set_header(vec!["Source", "Format", "Records", "Rejects", "Bytes"]);
        for f in &stats.files {
            table.add_row(vec![
                Cell::new(&f.path),
                Cell::new(&f.format),
                Cell::new(f.records),
                Cell::new(f.rejects),
                Cell::new(human_bytes(f.bytes)),
            ]);
        }
        println!("{table}");
    }
    Ok(())
}
