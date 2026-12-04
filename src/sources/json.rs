use super::Emitter;
use crate::model::Record;
use anyhow::{Context, Result};
use serde_json::Value;
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

pub fn read(path: &Path, emitter: &mut Emitter<'_>) -> Result<()> {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if ext == "jsonl" || ext == "ndjson" {
        read_lines(path, emitter)
    } else {
        read_whole(path, emitter)
    }
}

fn read_lines(path: &Path, emitter: &mut Emitter<'_>) -> Result<()> {
    let f = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut r = BufReader::with_capacity(1 << 20, f);
    let mut line = String::new();
    let mut n = 0u64;
    loop {
        line.clear();
        if r.read_line(&mut line)? == 0 {
            break;
        }
        n += 1;
        if n == 1 {
            if let Some(s) = line.strip_prefix('\u{feff}') {
                line = s.to_string();
            }
        }
        let text = line.trim();
        if text.is_empty() {
            continue;
        }
        match serde_json::from_str::<Value>(text) {
            Ok(v) => emit_value(v, n, emitter)?,
            Err(e) => emitter.reject(format!("line {n}: {e}"))?,
        }
    }
    Ok(())
}

fn read_whole(path: &Path, emitter: &mut Emitter<'_>) -> Result<()> {
    let mut bytes = Vec::new();
    File::open(path)?.read_to_end(&mut bytes)?;
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        bytes.drain(..3);
    }
    let value: Value =
        serde_json::from_slice(&bytes).with_context(|| format!("parse {}", path.display()))?;
    emit_value(value, 0, emitter)
}

fn emit_value(value: Value, line: u64, emitter: &mut Emitter<'_>) -> Result<()> {
    for item in expand(value) {
        let Some(obj) = item.as_object() else {
            emitter.reject(format!("line {line}: record is not a JSON object"))?;
            continue;
        };
        emitter.emit(Record {
            fields: obj.clone(),
            ..Default::default()
        })?;
    }
    Ok(())
}

fn expand(value: Value) -> Vec<Value> {
    match value {
        Value::Array(a) => a,
        Value::Object(m) => {
            for key in ["documents", "records", "results", "resultats"] {
                if let Some(Value::Array(a)) = m.get(key) {
                    return a.clone();
                }
            }
            vec![Value::Object(m)]
        }
        other => vec![other],
    }
}
