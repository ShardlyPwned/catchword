use anyhow::{Context, Result};
use rustc_hash::FxHashMap;
use std::fs::File;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;
use std::path::Path;
use xxhash_rust::xxh3::xxh3_64;

const DICT_MAGIC: &[u8; 8] = b"CWTOK02\0";
const LEN_MAGIC: &[u8; 8] = b"CWLEN01\0";
const ENTRY: usize = 24;
const K1: f32 = 1.2;
const B: f32 = 0.75;

#[derive(Clone, Copy, Default)]
struct DictEntry {
    hash: u64,
    offset: u64,
    count: u32,
}

pub struct TokenIndex {
    dict: Vec<DictEntry>,
    postings: File,
    lengths: Vec<u32>,
    avgdl: f32,
}

impl TokenIndex {
    pub fn open(dict_path: &Path, postings_path: &Path, lengths_path: &Path) -> Result<Self> {
        let mut f =
            File::open(dict_path).with_context(|| format!("open {}", dict_path.display()))?;
        let mut h = [0u8; 16];
        f.read_exact(&mut h)?;
        anyhow::ensure!(&h[..8] == DICT_MAGIC, "bad token dictionary magic");
        let n = u64::from_le_bytes(h[8..16].try_into().unwrap()) as usize;
        let mut buf = vec![0u8; n * ENTRY];
        f.read_exact(&mut buf)?;
        let mut dict = Vec::with_capacity(n);
        for i in 0..n {
            let o = i * ENTRY;
            dict.push(DictEntry {
                hash: u64::from_le_bytes(buf[o..o + 8].try_into().unwrap()),
                offset: u64::from_le_bytes(buf[o + 8..o + 16].try_into().unwrap()),
                count: u32::from_le_bytes(buf[o + 16..o + 20].try_into().unwrap()),
            });
        }
        let postings = File::open(postings_path)
            .with_context(|| format!("open {}", postings_path.display()))?;
        #[cfg(unix)]
        unsafe {
            libc::posix_fadvise(postings.as_raw_fd(), 0, 0, libc::POSIX_FADV_RANDOM);
        }

        let mut lf =
            File::open(lengths_path).with_context(|| format!("open {}", lengths_path.display()))?;
        let mut lh = [0u8; 16];
        lf.read_exact(&mut lh)?;
        anyhow::ensure!(&lh[..8] == LEN_MAGIC, "bad lengths magic");
        let count = u64::from_le_bytes(lh[8..16].try_into().unwrap()) as usize;
        let mut lbuf = vec![0u8; count * 4];
        lf.read_exact(&mut lbuf)?;
        let lengths: Vec<u32> = lbuf
            .chunks_exact(4)
            .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
            .collect();
        let total: u64 = lengths.iter().map(|&l| l as u64).sum();
        let avgdl = if lengths.is_empty() {
            1.0
        } else {
            (total as f32 / lengths.len() as f32).max(1.0)
        };

        Ok(Self {
            dict,
            postings,
            lengths,
            avgdl,
        })
    }

    fn entry(&self, hash: u64) -> Option<&DictEntry> {
        self.dict
            .binary_search_by_key(&hash, |e| e.hash)
            .ok()
            .map(|i| &self.dict[i])
    }

    fn postings(&self, e: &DictEntry) -> Result<Vec<(u32, u32)>> {
        let mut buf = vec![0u8; e.count as usize * 8];
        self.postings.read_exact_at(&mut buf, e.offset)?;
        Ok(buf
            .chunks_exact(8)
            .map(|c| {
                (
                    u32::from_le_bytes(c[..4].try_into().unwrap()),
                    u32::from_le_bytes(c[4..].try_into().unwrap()),
                )
            })
            .collect())
    }

    /// BM25 scores for an OR query over `tokens`. Terms absent from the
    /// dictionary are ignored; an empty result means no term matched.
    pub fn scores(&self, tokens: &[String]) -> Result<Vec<(u32, f32)>> {
        let n = self.lengths.len() as f32;
        if n == 0.0 || tokens.is_empty() {
            return Ok(Vec::new());
        }
        let mut scores: FxHashMap<u32, f32> = FxHashMap::default();
        for token in tokens {
            let hash = xxh3_64(token.as_bytes()) | 1;
            let Some(entry) = self.entry(hash) else {
                continue;
            };
            let df = entry.count as f32;
            let idf = (1.0 + (n - df + 0.5) / (df + 0.5)).ln();
            for (doc, tf) in self.postings(entry)? {
                let dl = self.lengths.get(doc as usize).copied().unwrap_or_default() as f32;
                let denom = tf as f32 + K1 * (1.0 - B + B * dl / self.avgdl);
                let term_score = idf * (tf as f32 * (K1 + 1.0)) / denom;
                *scores.entry(doc).or_insert(0.0) += term_score;
            }
        }
        let mut out: Vec<(u32, f32)> = scores.into_iter().collect();
        out.sort_unstable_by_key(|(doc, _)| *doc);
        Ok(out)
    }
}
