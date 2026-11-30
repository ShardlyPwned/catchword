use anyhow::{Context, Result};
use std::fs::File;
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;
use std::path::Path;
use xxhash_rust::xxh3::xxh3_64;

pub const MAGIC: &[u8; 8] = b"CWEXA01\0";
pub const HEADER: usize = 64;
pub const ENTRY: usize = 16;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Entry {
    pub hash: u64,
    /// doc_id if count == 1, byte offset into postings otherwise.
    pub value: u32,
    pub count: u32,
}

pub struct ExactIndex {
    file: File,
    table_size: u64,
    postings_start: u64,
}

impl ExactIndex {
    pub fn open(path: &Path) -> Result<Self> {
        let file = File::open(path).with_context(|| format!("open {}", path.display()))?;
        let len = file.metadata()?.len();
        anyhow::ensure!(len >= HEADER as u64, "truncated index: {}", path.display());
        let mut h = [0u8; HEADER];
        file.read_exact_at(&mut h, 0)?;
        anyhow::ensure!(&h[..8] == MAGIC, "bad magic: {}", path.display());
        let table_size = u64::from_le_bytes(h[8..16].try_into().unwrap());
        let postings_start = u64::from_le_bytes(h[32..40].try_into().unwrap());
        #[cfg(unix)]
        unsafe {
            libc::posix_fadvise(file.as_raw_fd(), 0, 0, libc::POSIX_FADV_RANDOM);
        }
        Ok(Self {
            file,
            table_size,
            postings_start,
        })
    }

    fn read_block(&self, block: u64) -> Result<[u8; 4096]> {
        let mut buf = [0u8; 4096];
        let n = self.file.read_at(&mut buf, block * 4096)?;
        anyhow::ensure!(n > 0, "lecture courte");
        Ok(buf)
    }

    fn entry(buf: &[u8; 4096], within: usize) -> Entry {
        Entry {
            hash: u64::from_le_bytes(buf[within..within + 8].try_into().unwrap()),
            value: u32::from_le_bytes(buf[within + 8..within + 12].try_into().unwrap()),
            count: u32::from_le_bytes(buf[within + 12..within + 16].try_into().unwrap()),
        }
    }

    pub fn lookup(&self, key: &str) -> Result<Vec<u32>> {
        let h = xxh3_64(key.as_bytes()) | 1;
        let mask = (self.table_size - 1) as usize;
        let mut idx = (h as usize) & mask;
        let mut block = u64::MAX;
        let mut buf = [0u8; 4096];
        for _ in 0..self.table_size {
            let pos = HEADER + idx * ENTRY;
            let b = (pos / 4096) as u64;
            if b != block {
                buf = self.read_block(b)?;
                block = b;
            }
            let e = Self::entry(&buf, pos % 4096);
            if e.hash == 0 {
                return Ok(Vec::new());
            }
            if e.hash == h {
                if e.count == 1 {
                    return Ok(vec![e.value]);
                }
                let start = self.postings_start + e.value as u64;
                let n = e.count as usize;
                let mut out = vec![0u8; n * 4];
                self.file.read_exact_at(&mut out, start)?;
                return Ok(out
                    .chunks_exact(4)
                    .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
                    .collect());
            }
            idx = (idx + 1) & mask;
        }
        Ok(Vec::new())
    }
}
