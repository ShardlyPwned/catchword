use crate::util::{glob_match, longest_literal};
use anyhow::{Context, Result};
use std::fs::File;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;
use std::path::Path;

const DICT_MAGIC: &[u8; 8] = b"CWTRG01\0";
const DICT_ENTRY: usize = 16;
const VERIFY_DATA_MAGIC: &[u8; 8] = b"CWVER01\0";
const VERIFY_INDEX_MAGIC: &[u8; 8] = b"CWVIDX1\0";
const VERIFY_MEMORY_LIMIT: u64 = 256 << 20;
const VALUE_SEPARATOR: u8 = 0x1f;

#[derive(Clone, Copy, Default)]
struct DictEntry {
    key: [u8; 3],
    offset: u64,
    count: u32,
}

pub struct TrigramIndex {
    dict: Vec<DictEntry>,
    postings: File,
    verify: VerifyStore,
}

impl TrigramIndex {
    pub fn open(
        dict_path: &Path,
        postings_path: &Path,
        verify_data_path: &Path,
        verify_index_path: &Path,
    ) -> Result<Self> {
        let mut f =
            File::open(dict_path).with_context(|| format!("open {}", dict_path.display()))?;
        let mut h = [0u8; 16];
        f.read_exact(&mut h)?;
        anyhow::ensure!(&h[..8] == DICT_MAGIC, "bad trigram dictionary magic");
        let n = u64::from_le_bytes(h[8..16].try_into().unwrap()) as usize;
        let mut buf = vec![0u8; n * DICT_ENTRY];
        f.read_exact(&mut buf)?;
        let mut dict = Vec::with_capacity(n);
        for i in 0..n {
            let o = i * DICT_ENTRY;
            dict.push(DictEntry {
                key: [buf[o], buf[o + 1], buf[o + 2]],
                offset: u64::from_le_bytes(buf[o + 4..o + 12].try_into().unwrap()),
                count: u32::from_le_bytes(buf[o + 12..o + 16].try_into().unwrap()),
            });
        }
        let postings = File::open(postings_path)
            .with_context(|| format!("open {}", postings_path.display()))?;
        #[cfg(unix)]
        unsafe {
            libc::posix_fadvise(postings.as_raw_fd(), 0, 0, libc::POSIX_FADV_RANDOM);
        }
        Ok(Self {
            dict,
            postings,
            verify: VerifyStore::open(verify_data_path, verify_index_path)?,
        })
    }

    fn entry(&self, tri: [u8; 3]) -> Option<&DictEntry> {
        self.dict
            .binary_search_by_key(&tri, |e| e.key)
            .ok()
            .map(|i| &self.dict[i])
    }

    fn postings(&self, e: &DictEntry) -> Result<Vec<u32>> {
        let mut buf = vec![0u8; e.count as usize * 4];
        self.postings.read_exact_at(&mut buf, e.offset)?;
        Ok(buf
            .chunks_exact(4)
            .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
            .collect())
    }

    /// Return verified document ids for a normalized glob pattern. The
    /// compact verify store avoids fetching compressed source documents.
    pub fn candidates(&self, pattern: &str) -> Result<Vec<u32>> {
        let literal = longest_literal(pattern);
        let b = literal.as_bytes();
        if b.len() < 3 {
            return Ok(Vec::new());
        }
        let mut tris: Vec<[u8; 3]> = b.windows(3).map(|w| [w[0], w[1], w[2]]).collect();
        tris.sort_unstable();
        tris.dedup();
        let mut chosen: Vec<&DictEntry> = Vec::new();
        for t in tris {
            if let Some(e) = self.entry(t) {
                chosen.push(e);
            } else {
                return Ok(Vec::new());
            }
        }
        chosen.sort_by_key(|e| e.count);
        chosen.truncate(6);
        if chosen.is_empty() {
            return Ok(Vec::new());
        }
        let mut lists = Vec::new();
        for e in chosen {
            lists.push(self.postings(e)?);
        }
        lists.sort_by_key(|l| l.len());
        let mut acc = lists[0].clone();
        for l in &lists[1..] {
            acc = intersect(&acc, l);
            if acc.is_empty() {
                break;
            }
        }
        let mut out = Vec::with_capacity(acc.len());
        for doc in acc {
            if self.verify.matches(doc, pattern)? {
                out.push(doc);
            }
        }
        Ok(out)
    }
}

fn intersect(a: &[u32], b: &[u32]) -> Vec<u32> {
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                out.push(a[i]);
                i += 1;
                j += 1;
            }
        }
    }
    out
}

enum VerifyData {
    Memory(Vec<u8>),
    File(File),
}

struct VerifyStore {
    data: VerifyData,
    offsets: Vec<u64>,
}

impl VerifyStore {
    fn open(data_path: &Path, index_path: &Path) -> Result<Self> {
        let size = std::fs::metadata(data_path)
            .with_context(|| format!("stat {}", data_path.display()))?
            .len();
        let mut data_file =
            File::open(data_path).with_context(|| format!("open {}", data_path.display()))?;
        let mut header = [0u8; 16];
        data_file.read_exact(&mut header)?;
        anyhow::ensure!(&header[..8] == VERIFY_DATA_MAGIC, "bad verify data magic");
        let data = if size <= VERIFY_MEMORY_LIMIT {
            let mut bytes = Vec::with_capacity(size as usize);
            data_file.read_to_end(&mut bytes)?;
            VerifyData::Memory(bytes)
        } else {
            #[cfg(unix)]
            unsafe {
                libc::posix_fadvise(data_file.as_raw_fd(), 0, 0, libc::POSIX_FADV_RANDOM);
            }
            VerifyData::File(data_file)
        };
        let mut idx =
            File::open(index_path).with_context(|| format!("open {}", index_path.display()))?;
        let mut ih = [0u8; 16];
        idx.read_exact(&mut ih)?;
        anyhow::ensure!(&ih[..8] == VERIFY_INDEX_MAGIC, "bad verify index magic");
        let n = u64::from_le_bytes(ih[8..16].try_into().unwrap()) as usize;
        let mut ibuf = vec![0u8; n * 8];
        idx.read_exact(&mut ibuf)?;
        let offsets: Vec<u64> = ibuf
            .chunks_exact(8)
            .map(|c| u64::from_le_bytes(c.try_into().unwrap()))
            .collect();
        anyhow::ensure!(!offsets.is_empty(), "verify index is empty");
        Ok(Self { data, offsets })
    }

    fn matches(&self, doc_id: u32, pattern: &str) -> Result<bool> {
        let i = doc_id as usize;
        let Some(&start) = self.offsets.get(i) else {
            return Ok(false);
        };
        let Some(&end) = self.offsets.get(i + 1) else {
            return Ok(false);
        };
        if start >= end {
            return Ok(false);
        }
        match &self.data {
            VerifyData::Memory(data) => {
                let bytes = data
                    .get(start as usize..end as usize)
                    .context("verify offset out of range")?;
                Ok(matches_any(bytes, pattern))
            }
            VerifyData::File(file) => {
                let mut buf = vec![0u8; (end - start) as usize];
                file.read_exact_at(&mut buf, 16 + start)?;
                Ok(matches_any(&buf, pattern))
            }
        }
    }
}

fn matches_any(bytes: &[u8], pattern: &str) -> bool {
    bytes
        .split(|&b| b == VALUE_SEPARATOR)
        .filter_map(|v| std::str::from_utf8(v).ok())
        .any(|v| glob_match(pattern, v))
}
