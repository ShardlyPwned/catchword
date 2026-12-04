use super::Emitter;
use crate::model::Record;
use anyhow::{Context, Result};
use serde_json::{Map, Value};
use std::path::Path;

pub fn read(path: &Path, emitter: &mut Emitter<'_>) -> Result<()> {
    let mut rdr = csv::ReaderBuilder::new()
        .flexible(false)
        .has_headers(true)
        .from_path(path)
        .with_context(|| format!("open csv {}", path.display()))?;

    let raw = rdr.headers()?.clone();
    let mut headers: Vec<String> = raw.iter().map(|s| s.to_string()).collect();
    for h in headers.iter_mut() {
        if let Some(s) = h.strip_prefix('\u{feff}') {
            *h = s.to_string();
        }
    }
    anyhow::ensure!(!headers.is_empty(), "csv has no header");

    let mut line = 1u64;
    for result in rdr.records() {
        line += 1;
        let row = match result {
            Ok(row) => row,
            Err(e) => {
                emitter.reject(format!("line {line}: {e}"))?;
                continue;
            }
        };
        if row.len() != headers.len() {
            emitter.reject(format!(
                "line {line}: width {} != {}",
                row.len(),
                headers.len()
            ))?;
            continue;
        }
        let mut fields = Map::new();
        for (h, v) in headers.iter().zip(row.iter()) {
            let v = v.trim();
            if !v.is_empty() {
                fields.insert(h.clone(), Value::String(v.to_string()));
            }
        }
        emitter.emit(Record {
            fields,
            ..Default::default()
        })?;
    }
    Ok(())
}
