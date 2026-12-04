use crate::model::{ReadStats, Record, Reject};
use anyhow::Result;
use std::fs;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Json,
    Csv,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Json => "json",
            Kind::Csv => "csv",
        }
    }
}

pub enum Event {
    Record(Record),
    Reject(Reject),
}

pub struct Emitter<'a> {
    pub source_file: String,
    pub sink: &'a mut dyn FnMut(Event) -> Result<()>,
    pub stats: ReadStats,
    next: u64,
}

impl<'a> Emitter<'a> {
    fn new(path: &Path, sink: &'a mut dyn FnMut(Event) -> Result<()>) -> Self {
        Self {
            source_file: path.to_string_lossy().to_string(),
            sink,
            stats: ReadStats::default(),
            next: 0,
        }
    }

    pub fn emit(&mut self, mut record: Record) -> Result<()> {
        self.next += 1;
        record.source_file = self.source_file.clone();
        record.source_record = self.next;
        self.stats.records += 1;
        (self.sink)(Event::Record(record))
    }

    pub fn reject(&mut self, reason: impl Into<String>) -> Result<()> {
        self.next += 1;
        self.stats.rejects += 1;
        (self.sink)(Event::Reject(Reject {
            source_file: self.source_file.clone(),
            source_record: self.next,
            reason: reason.into(),
        }))
    }
}

pub fn detect_kind(path: &Path) -> Result<Kind> {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "json" | "jsonl" | "ndjson" => Ok(Kind::Json),
        "csv" | "tsv" => Ok(Kind::Csv),
        _ => anyhow::bail!("unsupported file extension: {}", path.display()),
    }
}

pub fn read_source(
    path: &Path,
    sink: &mut dyn FnMut(Event) -> Result<()>,
) -> Result<(Kind, ReadStats)> {
    let kind = detect_kind(path)?;
    let size = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let mut emitter = Emitter::new(path, sink);
    match kind {
        Kind::Json => json::read(path, &mut emitter)?,
        Kind::Csv => csv::read(path, &mut emitter)?,
    }
    emitter.stats.bytes = size;
    let stats = emitter.stats.clone();
    Ok((kind, stats))
}

mod csv;
mod json;

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn collect(path: &Path) -> Vec<Record> {
        let mut out = Vec::new();
        read_source(path, &mut |e| {
            if let Event::Record(r) = e {
                out.push(r);
            }
            Ok(())
        })
        .unwrap();
        out
    }

    #[test]
    fn reads_jsonl() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.jsonl");
        let mut f = std::fs::File::create(&p).unwrap();
        writeln!(f, r#"{{"title":"Hello","n":1}}"#).unwrap();
        writeln!(f, r#"{{"title":"World","n":2}}"#).unwrap();
        let docs = collect(&p);
        assert_eq!(docs.len(), 2);
        assert_eq!(docs[1].strings("title"), vec!["World"]);
    }

    #[test]
    fn reads_csv() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.csv");
        let mut f = std::fs::File::create(&p).unwrap();
        writeln!(f, "title,n").unwrap();
        writeln!(f, "Hello,1").unwrap();
        let docs = collect(&p);
        assert_eq!(docs[0].strings("title"), vec!["Hello"]);
        assert_eq!(docs[0].strings("n"), vec!["1"]);
    }

    #[test]
    fn expands_json_array() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.json");
        let mut f = std::fs::File::create(&p).unwrap();
        writeln!(f, r#"[{{"title":"A"}},{{"title":"B"}}]"#).unwrap();
        assert_eq!(collect(&p).len(), 2);
    }

    #[test]
    fn rejects_invalid_json() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("bad.jsonl");
        let mut f = std::fs::File::create(&p).unwrap();
        writeln!(f, "{{not json}}").unwrap();
        let mut rejects = 0;
        read_source(&p, &mut |e| {
            if matches!(e, Event::Reject(_)) {
                rejects += 1;
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(rejects, 1);
    }

    #[test]
    fn source_record_counts_rejects() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("mixed.jsonl");
        let mut f = std::fs::File::create(&p).unwrap();
        writeln!(f, "{{not json}}").unwrap();
        writeln!(f, r#"{{"title":"ok"}}"#).unwrap();
        let mut seen = Vec::new();
        read_source(&p, &mut |e| {
            seen.push(match e {
                Event::Record(r) => ("record", r.source_record),
                Event::Reject(r) => ("reject", r.source_record),
            });
            Ok(())
        })
        .unwrap();
        assert_eq!(seen, vec![("reject", 1), ("record", 2)]);
    }

    #[test]
    fn rejects_bad_csv_width() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("bad.csv");
        let mut f = std::fs::File::create(&p).unwrap();
        writeln!(f, "a,b").unwrap();
        writeln!(f, "1").unwrap();
        let mut rejects = 0;
        read_source(&p, &mut |e| {
            if matches!(e, Event::Reject(_)) {
                rejects += 1;
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(rejects, 1);
    }

    #[test]
    fn strips_csv_bom() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("bom.csv");
        let mut f = std::fs::File::create(&p).unwrap();
        writeln!(f, "\u{feff}title").unwrap();
        writeln!(f, "Hello").unwrap();
        let mut docs = Vec::new();
        read_source(&p, &mut |e| {
            if let Event::Record(r) = e {
                docs.push(r);
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(docs[0].strings("title"), vec!["Hello"]);
    }
}
