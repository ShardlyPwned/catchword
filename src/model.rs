use crate::schema::Field;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Canonical record stored by ingestion and the document store.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Record {
    pub doc_id: u64,
    #[serde(default)]
    pub source_file: String,
    #[serde(default)]
    pub source_record: u64,
    #[serde(default)]
    pub fields: Map<String, Value>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub content_hash: String,
}

impl Record {
    pub fn values(&self, path: &str) -> Vec<&Value> {
        let mut cur = self.fields.get(path);
        if cur.is_none() {
            // Dot paths into nested objects.
            let mut value: Option<&Value> = self.fields.get(path.split('.').next().unwrap_or(path));
            for part in path.split('.').skip(1) {
                value = value.and_then(|v| v.as_object()).and_then(|o| o.get(part));
            }
            cur = value;
        }
        let Some(v) = cur else { return Vec::new() };
        flatten(v)
    }

    pub fn strings(&self, path: &str) -> Vec<String> {
        self.values(path)
            .into_iter()
            .flat_map(value_strings)
            .collect()
    }

    pub fn normalized(&self, field: &Field) -> Vec<String> {
        self.strings(&field.name)
            .into_iter()
            .map(|s| field.normalizer.apply(&s))
            .filter(|s| !s.is_empty())
            .collect()
    }

    /// Content hash over the source-independent fields, for deduplication.
    pub fn compute_hash(&mut self) {
        let bytes = serde_json::to_vec(&self.fields).unwrap_or_default();
        let hash = blake3::hash(&bytes);
        let hex = hash.to_hex();
        self.content_hash = hex.as_str()[..32].to_string();
    }
}

fn flatten(v: &Value) -> Vec<&Value> {
    match v {
        Value::Array(a) => a.iter().flat_map(flatten).collect(),
        Value::Null => Vec::new(),
        _ => vec![v],
    }
}

pub fn value_strings(v: &Value) -> Vec<String> {
    match v {
        Value::Null => Vec::new(),
        Value::String(s) => {
            let s = s.trim();
            if s.is_empty() {
                Vec::new()
            } else {
                vec![s.to_string()]
            }
        }
        Value::Number(n) => vec![n.to_string()],
        Value::Bool(b) => vec![b.to_string()],
        Value::Array(a) => a.iter().flat_map(value_strings).collect(),
        Value::Object(_) => Vec::new(),
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Reject {
    pub source_file: String,
    pub source_record: u64,
    pub reason: String,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct ReadStats {
    pub records: u64,
    pub rejects: u64,
    pub bytes: u64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn nested_and_arrays() {
        let r = Record {
            fields: json!({"title":"Hello","tags":["a","b"],"author":{"name":"Ada"}})
                .as_object()
                .unwrap()
                .clone(),
            ..Default::default()
        };
        assert_eq!(r.strings("title"), vec!["Hello"]);
        assert_eq!(r.strings("tags"), vec!["a", "b"]);
        assert_eq!(r.strings("author.name"), vec!["Ada"]);
    }

    #[test]
    fn hash_is_stable() {
        let mut a = Record {
            fields: json!({"a":"x"}).as_object().unwrap().clone(),
            ..Default::default()
        };
        let mut b = Record {
            doc_id: 99,
            fields: json!({"a":"x"}).as_object().unwrap().clone(),
            ..Default::default()
        };
        a.compute_hash();
        b.compute_hash();
        assert_eq!(a.content_hash, b.content_hash);
    }

    #[test]
    fn numbers_and_bools() {
        let r = Record {
            fields: json!({"n":12,"b":true}).as_object().unwrap().clone(),
            ..Default::default()
        };
        assert_eq!(r.strings("n"), vec!["12"]);
        assert_eq!(r.strings("b"), vec!["true"]);
    }

    #[test]
    fn missing_field_is_empty() {
        let r = Record::default();
        assert!(r.strings("missing").is_empty());
    }

    #[test]
    fn hash_changes_with_content() {
        let mut a = Record {
            fields: json!({"a":1}).as_object().unwrap().clone(),
            ..Default::default()
        };
        let mut b = Record {
            fields: json!({"a":2}).as_object().unwrap().clone(),
            ..Default::default()
        };
        a.compute_hash();
        b.compute_hash();
        assert_ne!(a.content_hash, b.content_hash);
    }
}
