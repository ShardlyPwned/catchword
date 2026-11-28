use crate::schema::Schema;
use crate::util::write_atomic;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Manifest {
    pub format: String,
    pub version: u32,
    pub created_at: i64,
    pub doc_count: u64,
    pub docs_path: String,
    pub docs_index: String,
    pub schema: Schema,
    #[serde(default)]
    pub exact: BTreeMap<String, String>,
    #[serde(default)]
    pub text: BTreeMap<String, TokenPaths>,
    #[serde(default)]
    pub trigram: BTreeMap<String, TrigramPaths>,
    #[serde(default)]
    pub build: serde_json::Value,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TrigramPaths {
    pub dictionary: String,
    pub postings: String,
    pub verify_data: String,
    pub verify_index: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TokenPaths {
    pub dictionary: String,
    pub postings: String,
    pub lengths: String,
}

impl Manifest {
    pub fn load(index_dir: &Path) -> Result<Self> {
        let p = index_dir.join("manifest.json");
        let text = std::fs::read_to_string(&p)
            .with_context(|| format!("read manifest {}", p.display()))?;
        let m: Manifest = serde_json::from_str(&text)?;
        anyhow::ensure!(
            m.format == "catchword-index-v2",
            "unknown index format: {}",
            m.format
        );
        Ok(m)
    }

    pub fn save(&self, index_dir: &Path) -> Result<()> {
        write_atomic(
            &index_dir.join("manifest.json"),
            &serde_json::to_vec_pretty(self)?,
        )
    }

    pub fn resolve(&self, index_dir: &Path, p: &str) -> PathBuf {
        let path = Path::new(p);
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            index_dir.join(path)
        }
    }
}
