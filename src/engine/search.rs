use crate::engine::docstore::DocStore;
use crate::engine::exact::ExactIndex;
use crate::engine::manifest::Manifest;
use crate::engine::token::TokenIndex;
use crate::engine::trigram::TrigramIndex;
use crate::model::value_strings;
use crate::normalize;
use crate::schema::{Field, FieldType};
use crate::snippet;
use crate::util::longest_literal;
use anyhow::{Context, Result};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Instant;

pub struct Engine {
    pub manifest: Manifest,
    pub docs: DocStore,
    exact: BTreeMap<String, ExactIndex>,
    text: BTreeMap<String, TokenIndex>,
    trigram: BTreeMap<String, TrigramIndex>,
}

pub struct SearchOptions {
    pub limit: usize,
    pub with_records: bool,
}

#[derive(Serialize)]
pub struct SearchResponse {
    pub query: String,
    pub total: usize,
    pub returned: usize,
    pub elapsed_ms: f64,
    pub records: Vec<Value>,
    pub doc_ids: Vec<u64>,
    pub scores: Vec<f64>,
    pub snippets: Vec<String>,
}

#[derive(Clone, Debug)]
struct ParsedTerm {
    field: Option<String>,
    value: String,
}

impl Engine {
    pub fn open(index_dir: &Path) -> Result<Self> {
        let manifest = Manifest::load(index_dir)?;
        let docs = DocStore::open(
            &manifest.resolve(index_dir, &manifest.docs_path),
            &manifest.resolve(index_dir, &manifest.docs_index),
        )?;
        let mut exact = BTreeMap::new();
        for (name, path) in &manifest.exact {
            exact.insert(
                name.clone(),
                ExactIndex::open(&manifest.resolve(index_dir, path))?,
            );
        }
        let mut text = BTreeMap::new();
        for (name, p) in &manifest.text {
            text.insert(
                name.clone(),
                TokenIndex::open(
                    &manifest.resolve(index_dir, &p.dictionary),
                    &manifest.resolve(index_dir, &p.postings),
                    &manifest.resolve(index_dir, &p.lengths),
                )?,
            );
        }
        let mut trigram = BTreeMap::new();
        for (name, p) in &manifest.trigram {
            trigram.insert(
                name.clone(),
                TrigramIndex::open(
                    &manifest.resolve(index_dir, &p.dictionary),
                    &manifest.resolve(index_dir, &p.postings),
                    &manifest.resolve(index_dir, &p.verify_data),
                    &manifest.resolve(index_dir, &p.verify_index),
                )?,
            );
        }
        Ok(Self {
            manifest,
            docs,
            exact,
            text,
            trigram,
        })
    }

    pub fn search(&self, query: &str, opts: &SearchOptions) -> Result<SearchResponse> {
        let started = Instant::now();
        let terms = parse_query(query);
        if terms.is_empty() {
            return Ok(empty_response(query));
        }

        let mut scores: FxHashMap<u32, f32> = FxHashMap::default();
        let mut filter: Option<FxHashSet<u32>> = None;
        let mut text_terms: Vec<String> = Vec::new();
        let mut snippet_fields: Vec<String> = Vec::new();
        let mut has_text = false;

        for term in &terms {
            if let Some(name) = &term.field {
                let field = self
                    .manifest
                    .schema
                    .field(name)
                    .with_context(|| format!("unknown field: {name}"))?;
                match field.kind {
                    FieldType::Text => {
                        let tokens = normalize::tokenize(&term.value);
                        if tokens.is_empty() {
                            return Ok(empty_response(query));
                        }
                        has_text = true;
                        let idx = self
                            .text
                            .get(&field.name)
                            .with_context(|| format!("text index missing for {}", field.name))?;
                        add_scores(&mut scores, idx.scores(&tokens)?);
                        text_terms.extend(tokens);
                        push_unique(&mut snippet_fields, &field.name);
                    }
                    FieldType::Exact => {
                        let set = self.exact_candidates(field, &term.value)?;
                        intersect_filter(&mut filter, set);
                    }
                    FieldType::Trigram => {
                        let set = self.trigram_candidates(field, &term.value)?;
                        intersect_filter(&mut filter, set);
                    }
                }
            } else {
                let fields = self.manifest.schema.default_text_fields();
                if fields.is_empty() {
                    anyhow::bail!("no default_text_fields configured");
                }
                let tokens = normalize::tokenize(&term.value);
                if tokens.is_empty() {
                    return Ok(empty_response(query));
                }
                has_text = true;
                for field in &fields {
                    if let Some(idx) = self.text.get(&field.name) {
                        add_scores(&mut scores, idx.scores(&tokens)?);
                    }
                    push_unique(&mut snippet_fields, &field.name);
                }
                text_terms.extend(tokens);
            }
        }

        let mut hits: Vec<(u32, f32)> = if has_text && scores.is_empty() {
            Vec::new()
        } else if scores.is_empty() {
            match &filter {
                Some(set) => set.iter().map(|id| (*id, 0.0)).collect(),
                None => Vec::new(),
            }
        } else {
            scores.into_iter().collect()
        };
        if let Some(set) = &filter {
            hits.retain(|(id, _)| set.contains(id));
        }
        hits.sort_unstable_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        let total = hits.len();
        hits.truncate(opts.limit);

        let mut records = Vec::new();
        let mut doc_ids = Vec::with_capacity(hits.len());
        let mut out_scores = Vec::with_capacity(hits.len());
        let mut snippets = Vec::with_capacity(hits.len());
        for (id, score) in &hits {
            doc_ids.push(*id as u64);
            out_scores.push(*score as f64);
            if opts.with_records {
                let mut record = self.docs.get(*id as u64)?;
                let snip = self.snippet_for(&record, &text_terms, &snippet_fields);
                if let Some(obj) = record.as_object_mut() {
                    obj.insert("_score".into(), json!(score));
                    if !snip.is_empty() {
                        obj.insert("_snippet".into(), json!(snip));
                    }
                }
                snippets.push(snip);
                records.push(record);
            } else {
                snippets.push(String::new());
            }
        }

        Ok(SearchResponse {
            query: query.to_string(),
            total,
            returned: doc_ids.len(),
            elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
            records,
            doc_ids,
            scores: out_scores,
            snippets,
        })
    }

    fn exact_candidates(&self, field: &Field, value: &str) -> Result<FxHashSet<u32>> {
        let idx = self
            .exact
            .get(&field.name)
            .with_context(|| format!("exact index missing for {}", field.name))?;
        let key = field.normalizer.apply(value);
        Ok(idx.lookup(&key)?.into_iter().collect())
    }

    fn trigram_candidates(&self, field: &Field, pattern: &str) -> Result<FxHashSet<u32>> {
        let idx = self
            .trigram
            .get(&field.name)
            .with_context(|| format!("trigram index missing for {}", field.name))?;
        let folded = field.normalizer.apply(pattern);
        if longest_literal(&folded).len() < 3 {
            anyhow::bail!(
                "trigram query for {} needs at least 3 non-wildcard characters",
                field.name
            );
        }
        Ok(idx.candidates(&folded)?.into_iter().collect())
    }

    fn snippet_for(&self, record: &Value, terms: &[String], fields: &[String]) -> String {
        if terms.is_empty() {
            return String::new();
        }
        for field in fields {
            for value in field_values(record, field) {
                if let Some(s) = snippet::make_snippet(&value, terms, 180) {
                    return s;
                }
            }
        }
        String::new()
    }

    pub fn record(&self, doc_id: u64) -> Result<Value> {
        self.docs.get(doc_id)
    }
}

fn empty_response(query: &str) -> SearchResponse {
    SearchResponse {
        query: query.to_string(),
        total: 0,
        returned: 0,
        elapsed_ms: 0.0,
        records: Vec::new(),
        doc_ids: Vec::new(),
        scores: Vec::new(),
        snippets: Vec::new(),
    }
}

fn add_scores(acc: &mut FxHashMap<u32, f32>, list: Vec<(u32, f32)>) {
    for (id, score) in list {
        *acc.entry(id).or_insert(0.0) += score;
    }
}

fn intersect_filter(filter: &mut Option<FxHashSet<u32>>, set: FxHashSet<u32>) {
    *filter = Some(match filter.take() {
        None => set,
        Some(prev) => prev.intersection(&set).copied().collect(),
    });
}

fn push_unique(values: &mut Vec<String>, value: &str) {
    if !values.iter().any(|v| v == value) {
        values.push(value.to_string());
    }
}

fn field_values(record: &Value, field: &str) -> Vec<String> {
    let Some(fields) = record.get("fields") else {
        return Vec::new();
    };
    if let Some(value) = fields.get(field) {
        return value_strings(value);
    }
    let mut value = fields;
    for part in field.split('.') {
        let Some(next) = value.get(part) else {
            return Vec::new();
        };
        value = next;
    }
    value_strings(value)
}

fn parse_query(query: &str) -> Vec<ParsedTerm> {
    let mut out: Vec<ParsedTerm> = Vec::new();
    for token in split_tokens(query) {
        if let Some((name, rest)) = token.split_once(':') {
            if is_field_name(name) {
                out.push(ParsedTerm {
                    field: Some(name.to_string()),
                    value: rest.to_string(),
                });
                continue;
            }
        }
        match out.last_mut() {
            // `body:*brown fox*` - an unclosed wildcard keeps the following
            // words in the same field value.
            Some(last) if last.field.is_some() && has_open_wildcard(&last.value) => {
                last.value.push(' ');
                last.value.push_str(&token);
            }
            _ => out.push(ParsedTerm {
                field: None,
                value: token,
            }),
        }
    }
    for term in &mut out {
        term.value = unquote(term.value.trim()).trim().to_string();
    }
    out.retain(|t| !t.value.is_empty());
    out
}

fn split_tokens(query: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = query.chars().peekable();
    while chars.peek().is_some() {
        while chars.peek().is_some_and(|c| c.is_whitespace()) {
            chars.next();
        }
        let mut token = String::new();
        let mut quote = None;
        while let Some(&c) = chars.peek() {
            if let Some(q) = quote {
                token.push(c);
                chars.next();
                if c == q {
                    quote = None;
                }
            } else if c == '"' || c == '\'' {
                quote = Some(c);
                token.push(c);
                chars.next();
            } else if c.is_whitespace() {
                break;
            } else {
                token.push(c);
                chars.next();
            }
        }
        if !token.is_empty() {
            out.push(token);
        }
    }
    out
}

fn has_open_wildcard(value: &str) -> bool {
    value.bytes().filter(|&b| b == b'*').count() % 2 == 1
}

fn is_field_name(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
}

fn unquote(s: &str) -> &str {
    let b = s.as_bytes();
    if b.len() >= 2
        && ((b[0] == b'"' && b[b.len() - 1] == b'"') || (b[0] == b'\'' && b[b.len() - 1] == b'\''))
    {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::glob_match;

    #[test]
    fn parses_fields_and_values() {
        let t = parse_query("title:Hello body:*brown fox*");
        assert_eq!(t.len(), 2);
        assert_eq!(t[0].field.as_deref(), Some("title"));
        assert_eq!(t[0].value, "Hello");
        assert_eq!(t[1].value, "*brown fox*");
    }

    #[test]
    fn parses_bare_terms_next_to_fields() {
        let t = parse_query("category:news Hello world");
        assert_eq!(t.len(), 3);
        assert_eq!(t[0].field.as_deref(), Some("category"));
        assert_eq!(t[0].value, "news");
        assert_eq!(t[1].field, None);
        assert_eq!(t[1].value, "Hello");
        assert_eq!(t[2].field, None);
        assert_eq!(t[2].value, "world");
    }

    #[test]
    fn keeps_quoted_values_together() {
        let t = parse_query("title:\"hello world\" plain");
        assert_eq!(t.len(), 2);
        assert_eq!(t[0].field.as_deref(), Some("title"));
        assert_eq!(t[0].value, "hello world");
        assert_eq!(t[1].field, None);
        assert_eq!(t[1].value, "plain");
    }

    #[test]
    fn does_not_split_url_value() {
        let t = parse_query("url:https://example.test/a?x=1");
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].field.as_deref(), Some("url"));
        assert_eq!(t[0].value, "https://example.test/a?x=1");
    }

    #[test]
    fn bare_terms() {
        let t = parse_query("hello world");
        assert_eq!(t.len(), 2);
        assert!(t.iter().all(|x| x.field.is_none()));
    }

    #[test]
    fn glob() {
        assert!(glob_match("a*c", "abbbc"));
        assert!(glob_match("a?c", "abc"));
        assert!(!glob_match("a?c", "abbc"));
        assert!(glob_match("*fox*", "the fox"));
    }
}
