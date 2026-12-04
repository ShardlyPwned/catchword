use crate::engine::manifest::Manifest;
use crate::engine::search::{Engine, SearchOptions, SearchResponse};
use crate::util::write_atomic;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

const COLLECTION_FORMAT: &str = "catchword-collection-v1";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Collection {
    pub format: String,
    pub version: u32,
    #[serde(default)]
    pub segments: Vec<CollectionSegment>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CollectionSegment {
    pub name: String,
    pub base: u64,
    pub doc_count: u64,
    pub path: String,
}

pub struct Segment {
    pub base: u64,
    pub engine: Engine,
}

pub struct MultiEngine {
    pub root: PathBuf,
    pub collection: Collection,
    pub segments: Vec<Segment>,
}

impl Collection {
    pub fn load(root: &Path) -> Result<Self> {
        let path = root.join("collection.json");
        if path.exists() {
            let text = fs::read_to_string(&path)
                .with_context(|| format!("read collection {}", path.display()))?;
            let collection: Collection = serde_json::from_str(&text)?;
            anyhow::ensure!(
                collection.format == COLLECTION_FORMAT,
                "unknown collection format: {}",
                collection.format
            );
            return Ok(collection);
        }
        if root.join("manifest.json").exists() {
            let manifest = Manifest::load(root)?;
            return Ok(Self::single(root, &manifest));
        }
        anyhow::bail!("no collection.json or manifest.json in {}", root.display())
    }

    pub fn load_or_empty(root: &Path) -> Result<Self> {
        if root.join("collection.json").exists() || root.join("manifest.json").exists() {
            Self::load(root)
        } else {
            Ok(Self {
                format: COLLECTION_FORMAT.to_string(),
                version: 1,
                segments: Vec::new(),
            })
        }
    }

    fn single(root: &Path, manifest: &Manifest) -> Self {
        let name = root
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("index")
            .to_string();
        Self {
            format: COLLECTION_FORMAT.to_string(),
            version: 1,
            segments: vec![CollectionSegment {
                name,
                base: 0,
                doc_count: manifest.doc_count,
                path: ".".to_string(),
            }],
        }
    }

    pub fn save(&self, root: &Path) -> Result<()> {
        fs::create_dir_all(root)?;
        write_atomic(
            &root.join("collection.json"),
            &serde_json::to_vec_pretty(self)?,
        )
    }

    pub fn total_docs(&self) -> u64 {
        self.segments.iter().map(|s| s.doc_count).sum()
    }
}

impl MultiEngine {
    pub fn open(root: &Path) -> Result<Self> {
        let collection = Collection::load(root)?;
        let mut segments = Vec::with_capacity(collection.segments.len());
        for segment in &collection.segments {
            let dir = if segment.path == "." {
                root.to_path_buf()
            } else {
                let p = Path::new(&segment.path);
                if p.is_absolute() {
                    p.to_path_buf()
                } else {
                    root.join(p)
                }
            };
            let engine = Engine::open(&dir)
                .with_context(|| format!("open segment {} at {}", segment.name, dir.display()))?;
            anyhow::ensure!(
                engine.manifest.doc_count == segment.doc_count,
                "segment {} has {} docs, collection says {}",
                segment.name,
                engine.manifest.doc_count,
                segment.doc_count
            );
            segments.push(Segment {
                base: segment.base,
                engine,
            });
        }
        Ok(Self {
            root: root.to_path_buf(),
            collection,
            segments,
        })
    }

    pub fn total_docs(&self) -> u64 {
        self.segments
            .iter()
            .map(|s| s.engine.manifest.doc_count)
            .sum()
    }

    pub fn add_segment(root: &Path, segment_dir: &Path) -> Result<Collection> {
        let manifest = Manifest::load(segment_dir)?;
        let mut collection = Collection::load_or_empty(root)?;
        let name = segment_dir
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .context("segment directory has no name")?
            .to_string();
        anyhow::ensure!(
            !collection.segments.iter().any(|s| s.name == name),
            "segment already exists: {name}"
        );
        let base = collection
            .segments
            .last()
            .map(|s| s.base + s.doc_count)
            .unwrap_or(0);
        let path = segment_dir
            .strip_prefix(root)
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|_| segment_dir.to_string_lossy().to_string());
        collection.segments.push(CollectionSegment {
            name,
            base,
            doc_count: manifest.doc_count,
            path,
        });
        collection.save(root)?;
        Ok(collection)
    }

    pub fn search(&self, query: &str, opts: &SearchOptions) -> Result<SearchResponse> {
        struct Hit {
            global: u64,
            score: f64,
            record: Option<Value>,
            snippet: String,
        }

        let started = Instant::now();
        let mut total = 0usize;
        let mut hits: Vec<Hit> = Vec::new();
        for segment in &self.segments {
            let resp = segment.engine.search(
                query,
                &SearchOptions {
                    limit: opts.limit.max(1),
                    with_records: opts.with_records,
                },
            )?;
            total += resp.total;
            for (i, id) in resp.doc_ids.iter().enumerate() {
                let global = segment.base + id;
                let score = resp.scores.get(i).copied().unwrap_or(0.0);
                let mut record = resp.records.get(i).cloned();
                if let Some(value) = record.as_mut() {
                    if let Some(obj) = value.as_object_mut() {
                        obj.insert("doc_id".into(), json!(global));
                        obj.insert("_score".into(), json!(score));
                    }
                }
                hits.push(Hit {
                    global,
                    score,
                    record,
                    snippet: resp.snippets.get(i).cloned().unwrap_or_default(),
                });
            }
        }
        hits.sort_unstable_by(|a, b| b.score.total_cmp(&a.score).then(a.global.cmp(&b.global)));
        hits.truncate(opts.limit);
        let mut records = Vec::new();
        let mut doc_ids = Vec::with_capacity(hits.len());
        let mut scores = Vec::with_capacity(hits.len());
        let mut snippets = Vec::with_capacity(hits.len());
        for hit in hits {
            doc_ids.push(hit.global);
            scores.push(hit.score);
            snippets.push(hit.snippet);
            if let Some(record) = hit.record {
                records.push(record);
            }
        }
        Ok(SearchResponse {
            query: query.to_string(),
            total,
            returned: doc_ids.len(),
            elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
            records,
            doc_ids,
            scores,
            snippets,
        })
    }

    pub fn record(&self, global_id: u64) -> Result<Value> {
        let segment = self.segment_for(global_id)?;
        let mut value = segment.engine.record(global_id - segment.base)?;
        if let Some(obj) = value.as_object_mut() {
            obj.insert("doc_id".into(), json!(global_id));
        }
        Ok(value)
    }

    fn segment_for(&self, global_id: u64) -> Result<&Segment> {
        self.segments
            .iter()
            .find(|s| global_id >= s.base && global_id < s.base + s.engine.manifest.doc_count)
            .with_context(|| format!("document {global_id} not found"))
    }
}
