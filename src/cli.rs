use crate::engine::build::{self, BuildOptions};
use crate::engine::multi::MultiEngine;
use crate::engine::search::SearchOptions;
use crate::ingest::{self, IngestOptions};
use crate::schema::Schema;
use crate::util::human_bytes;
use anyhow::{Context, Result};
use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use clap_complete::generate;
use comfy_table::{Cell, Table, presets::UTF8_FULL};
use serde_json::Value;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Parser, Debug)]
#[command(
    name = "catchword",
    version,
    about = "Catchword: schema-driven local search engine"
)]
pub struct Cli {
    #[arg(long, global = true, default_value = "index", env = "CATCHWORD_INDEX")]
    pub index: PathBuf,

    #[arg(
        long,
        global = true,
        default_value = "sources",
        env = "CATCHWORD_SOURCES"
    )]
    pub sources: PathBuf,

    #[arg(
        long,
        global = true,
        default_value = "schema.toml",
        env = "CATCHWORD_SCHEMA"
    )]
    pub schema: PathBuf,

    #[arg(long, global = true)]
    pub quiet: bool,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Ingest JSONL/CSV files into canonical JSONL.
    Ingest {
        paths: Vec<PathBuf>,
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long)]
        no_dedup: bool,
        #[arg(long)]
        json: bool,
        /// Build and add an incremental segment with this name.
        #[arg(long)]
        segment: Option<String>,
    },
    /// Search the index.
    Search {
        query: String,
        #[arg(long, default_value_t = 20)]
        limit: usize,
        #[arg(long, value_enum, default_value_t = OutputFormat::Table)]
        format: OutputFormat,
    },
    /// Show a full record.
    Record { id: u64 },
    /// Index statistics.
    Stats {
        #[arg(long)]
        json: bool,
    },
    /// List source files.
    Sources,
    /// Index management.
    Index {
        #[command(subcommand)]
        command: IndexCommand,
    },
    /// Generate shell completion.
    Completion {
        #[arg(value_enum)]
        shell: ShellArg,
    },
    /// Local HTTP API.
    Serve {
        #[arg(long, default_value = "127.0.0.1:1337")]
        bind: String,
    },
}

#[derive(Subcommand, Debug)]
pub enum IndexCommand {
    Build {
        #[arg(long)]
        records: Option<PathBuf>,
        #[arg(long)]
        out: Option<PathBuf>,
    },
    Add {
        #[arg(long)]
        segment: PathBuf,
    },
    Verify,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum OutputFormat {
    Table,
    Json,
    Csv,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum ShellArg {
    Bash,
    Zsh,
    Fish,
    Powershell,
    Elvish,
}

impl ShellArg {
    fn shell(self) -> clap_complete::Shell {
        match self {
            ShellArg::Bash => clap_complete::Shell::Bash,
            ShellArg::Zsh => clap_complete::Shell::Zsh,
            ShellArg::Fish => clap_complete::Shell::Fish,
            ShellArg::Powershell => clap_complete::Shell::PowerShell,
            ShellArg::Elvish => clap_complete::Shell::Elvish,
        }
    }
}

pub fn run() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Ingest {
            paths,
            out,
            no_dedup,
            json,
            segment,
        } => {
            let paths = resolve_paths(paths, &cli.sources)?;
            let out_dir = if let Some(name) = &segment {
                anyhow::ensure!(
                    !name.contains('/') && !name.contains(".."),
                    "invalid segment name"
                );
                cli.index.join("segments").join(name)
            } else {
                out.unwrap_or_else(|| cli.index.join("staging"))
            };
            ingest::run(IngestOptions {
                paths,
                out_dir: out_dir.clone(),
                dedup: !no_dedup,
                json,
                quiet: cli.quiet,
            })?;
            if let Some(name) = segment {
                let schema = Schema::load(&cli.schema)?;
                let records = out_dir.join("records.jsonl");
                let report = build::build(&BuildOptions {
                    records,
                    out_dir: out_dir.clone(),
                    schema,
                })?;
                let collection = MultiEngine::add_segment(&cli.index, &out_dir)?;
                println!("segment {name} added");
                println!("{}", serde_json::to_string_pretty(&report)?);
                println!("{}", serde_json::to_string_pretty(&collection)?);
            }
            Ok(())
        }
        Command::Search {
            query,
            limit,
            format,
        } => {
            let engine = MultiEngine::open(&cli.index)?;
            let resp = engine.search(
                &query,
                &SearchOptions {
                    limit,
                    with_records: true,
                },
            )?;
            print_search(&resp, format)
        }
        Command::Record { id } => {
            let engine = MultiEngine::open(&cli.index)?;
            println!("{}", serde_json::to_string_pretty(&engine.record(id)?)?);
            Ok(())
        }
        Command::Stats { json } => stats(&cli.index, json),
        Command::Sources => sources(&cli.sources),
        Command::Index { command } => match command {
            IndexCommand::Build { records, out } => {
                let records =
                    records.unwrap_or_else(|| cli.index.join("staging").join("records.jsonl"));
                let out = out.unwrap_or_else(|| cli.index.join("current"));
                let schema = Schema::load(&cli.schema)?;
                let report = build::build(&BuildOptions {
                    records,
                    out_dir: out,
                    schema,
                })?;
                println!("{}", serde_json::to_string_pretty(&report)?);
                Ok(())
            }
            IndexCommand::Add { segment } => {
                let c = MultiEngine::add_segment(&cli.index, &segment)?;
                println!("{}", serde_json::to_string_pretty(&c)?);
                Ok(())
            }
            IndexCommand::Verify => {
                let engine = MultiEngine::open(&cli.index)?;
                println!(
                    "index OK: {} docs, {} segments",
                    engine.total_docs(),
                    engine.segments.len()
                );
                Ok(())
            }
        },
        Command::Completion { shell } => {
            let mut cmd = Cli::command();
            generate(shell.shell(), &mut cmd, "catchword", &mut io::stdout());
            Ok(())
        }
        Command::Serve { bind } => {
            let rt = tokio::runtime::Runtime::new()?;
            rt.block_on(crate::server::serve(cli.index, cli.sources, &bind))
        }
    }
}

fn resolve_paths(mut paths: Vec<PathBuf>, default_dir: &Path) -> Result<Vec<PathBuf>> {
    if paths.is_empty() {
        paths = expand_dir(default_dir)?;
    } else {
        let mut expanded = Vec::new();
        for p in paths {
            if p.is_dir() {
                expanded.extend(expand_dir(&p)?);
            } else {
                expanded.push(p);
            }
        }
        paths = expanded;
    }
    anyhow::ensure!(!paths.is_empty(), "no source files found");
    Ok(paths)
}

fn expand_dir(dir: &Path) -> Result<Vec<PathBuf>> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
        for entry in
            std::fs::read_dir(dir).with_context(|| format!("read_dir {}", dir.display()))?
        {
            let entry = entry?;
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out)?;
            } else if path.is_file() {
                out.push(path);
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(dir, &mut out)?;
    out.sort();
    Ok(out)
}

fn sources(dir: &Path) -> Result<()> {
    let paths = expand_dir(dir)?;
    let mut table = Table::new();
    table.load_preset(UTF8_FULL);
    table.set_header(vec!["Source", "Size"]);
    for path in paths {
        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        table.add_row(vec![
            Cell::new(path.strip_prefix(dir).unwrap_or(&path).to_string_lossy()),
            Cell::new(human_bytes(size)),
        ]);
    }
    println!("{table}");
    Ok(())
}

fn stats(index: &Path, json: bool) -> Result<()> {
    let engine = MultiEngine::open(index)?;
    let total = engine.total_docs();
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "doc_count": total,
                "segments": engine.segments.len(),
                "collection": engine.collection,
            }))?
        );
    } else {
        println!("documents  {total}");
        println!("segments   {}", engine.segments.len());
        for s in &engine.segments {
            println!(
                "  base={} docs={} schema={}",
                s.base, s.engine.manifest.doc_count, s.engine.manifest.schema.index.name
            );
        }
    }
    Ok(())
}

fn print_search(resp: &crate::engine::search::SearchResponse, format: OutputFormat) -> Result<()> {
    match format {
        OutputFormat::Json => println!("{}", serde_json::to_string_pretty(resp)?),
        OutputFormat::Csv => {
            println!("doc_id,score,source,snippet");
            for (i, r) in resp.records.iter().enumerate() {
                println!(
                    "{},{:.4},{},{}",
                    r.get("doc_id").and_then(|v| v.as_u64()).unwrap_or(0),
                    resp.scores.get(i).copied().unwrap_or(0.0),
                    csv_escape(r.get("source_file").and_then(|v| v.as_str()).unwrap_or("")),
                    csv_escape(resp.snippets.get(i).map(String::as_str).unwrap_or(""))
                );
            }
        }
        OutputFormat::Table => {
            let mut table = Table::new();
            table.load_preset(UTF8_FULL);
            table.set_header(vec!["score", "doc_id", "source", "snippet"]);
            for (i, r) in resp.records.iter().enumerate() {
                let fields = r.get("fields").cloned().unwrap_or(Value::Null);
                let snippet = resp
                    .snippets
                    .get(i)
                    .filter(|s| !s.is_empty())
                    .cloned()
                    .unwrap_or_else(|| compact_json(&fields));
                table.add_row(vec![
                    Cell::new(format!("{:.3}", resp.scores.get(i).copied().unwrap_or(0.0))),
                    Cell::new(r.get("doc_id").and_then(|v| v.as_u64()).unwrap_or(0)),
                    Cell::new(r.get("source_file").and_then(|v| v.as_str()).unwrap_or("")),
                    Cell::new(snippet),
                ]);
            }
            println!("{table}");
            println!(
                "{} results, {} shown, {:.3} ms",
                resp.total, resp.returned, resp.elapsed_ms
            );
        }
    }
    Ok(())
}

fn compact_json(v: &Value) -> String {
    let s = serde_json::to_string(v).unwrap_or_default();
    if s.chars().count() > 160 {
        let mut out: String = s.chars().take(157).collect();
        out.push_str("...");
        out
    } else {
        s
    }
}

fn csv_escape(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn parses_search() {
        let cli = Cli::try_parse_from(["catchword", "search", "title:hello"]).unwrap();
        assert!(matches!(cli.command, Command::Search { .. }));
    }

    #[test]
    fn parses_index_build() {
        let cli =
            Cli::try_parse_from(["catchword", "index", "build", "--records", "x.jsonl"]).unwrap();
        assert!(matches!(cli.command, Command::Index { .. }));
    }
}
