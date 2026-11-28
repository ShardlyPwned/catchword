use anyhow::{Context, Result};
use serde_json::Value;
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Seek, SeekFrom, Write};
use std::os::unix::fs::FileExt;
use std::path::Path;

const BLOCK_MAGIC: &[u8; 8] = b"CWDOC03\0";
const HEADER: u64 = 16;
const BLOCK_DOCS: u64 = 64;

/// Block-compressed document store: 64 JSON lines per zstd frame.
pub struct DocStore {
    data: File,
    offsets: Vec<u64>,
    doc_count: u64,
}

impl DocStore {
    pub fn build(data: &Path, out_data: &Path, out_idx: &Path) -> Result<u64> {
        let f = File::open(data).with_context(|| format!("open {}", data.display()))?;
        let mut r = BufReader::with_capacity(1 << 20, f);
        let mut out = BufWriter::with_capacity(4 << 20, File::create(out_data)?);
        let mut idx = BufWriter::with_capacity(1 << 20, File::create(out_idx)?);
        out.write_all(BLOCK_MAGIC)?;
        out.write_all(&0u64.to_le_bytes())?;
        let mut offset = HEADER;
        let mut count = 0u64;
        let mut block: Vec<u8> = Vec::with_capacity(1 << 20);
        let mut block_docs = 0u64;
        let mut buf = Vec::new();
        loop {
            buf.clear();
            let n = r.read_until(b'\n', &mut buf)?;
            if n == 0 {
                break;
            }
            let raw = buf.strip_suffix(b"\n").unwrap_or(&buf);
            let v: Value = serde_json::from_slice(raw)
                .with_context(|| format!("invalid JSON in record {count}"))?;
            let id = v.get("doc_id").and_then(|x| x.as_u64()).unwrap_or(count);
            anyhow::ensure!(id == count, "doc_id {id} != expected {count}");
            if block_docs > 0 {
                block.push(b'\n');
            }
            block.extend_from_slice(raw);
            block_docs += 1;
            count += 1;
            if block_docs == BLOCK_DOCS {
                flush_block(&mut block, &mut block_docs, &mut out, &mut idx, &mut offset)?;
            }
        }
        flush_block(&mut block, &mut block_docs, &mut out, &mut idx, &mut offset)?;
        out.flush()?;
        let mut f = out.into_inner()?;
        f.seek(SeekFrom::Start(8))?;
        f.write_all(&count.to_le_bytes())?;
        f.flush()?;
        Ok(count)
    }

    pub fn open(data: &Path, offsets_path: &Path) -> Result<Self> {
        let data_file = File::open(data).with_context(|| format!("open {}", data.display()))?;
        let mut header = [0u8; 16];
        data_file
            .read_exact_at(&mut header, 0)
            .with_context(|| format!("read header {}", data.display()))?;
        anyhow::ensure!(&header[..8] == BLOCK_MAGIC, "bad doc store magic");
        let doc_count = u64::from_le_bytes(header[8..16].try_into().unwrap());
        let raw = std::fs::read(offsets_path)
            .with_context(|| format!("read offsets {}", offsets_path.display()))?;
        anyhow::ensure!(raw.len() % 8 == 0, "invalid offsets file");
        let offsets: Vec<u64> = raw
            .chunks_exact(8)
            .map(|c| u64::from_le_bytes(c.try_into().unwrap()))
            .collect();
        let blocks = doc_count.div_ceil(BLOCK_DOCS) as usize;
        anyhow::ensure!(
            offsets.len() == blocks,
            "expected {blocks} block offsets, got {}",
            offsets.len()
        );
        Ok(Self {
            data: data_file,
            offsets,
            doc_count,
        })
    }

    pub fn get(&self, doc_id: u64) -> Result<Value> {
        anyhow::ensure!(doc_id < self.doc_count, "doc_id {doc_id} out of range");
        let block = doc_id / BLOCK_DOCS;
        let local = (doc_id % BLOCK_DOCS) as usize;
        let mut h = [0u8; 8];
        self.data
            .read_exact_at(&mut h, self.offsets[block as usize])?;
        let clen = u32::from_le_bytes(h[..4].try_into().unwrap()) as usize;
        let rlen = u32::from_le_bytes(h[4..8].try_into().unwrap()) as usize;
        let mut comp = vec![0u8; clen];
        self.data
            .read_exact_at(&mut comp, self.offsets[block as usize] + 8)?;
        let raw = zstd::stream::decode_all(&comp[..]).context("zstd decode")?;
        anyhow::ensure!(raw.len() == rlen, "decompressed block size mismatch");
        let text = std::str::from_utf8(&raw).context("invalid UTF-8 in doc block")?;
        let line = text
            .split('\n')
            .nth(local)
            .with_context(|| format!("doc {doc_id} missing from block {block}"))?;
        Ok(serde_json::from_str(line)?)
    }
}

fn flush_block(
    block: &mut Vec<u8>,
    block_docs: &mut u64,
    out: &mut BufWriter<File>,
    idx: &mut BufWriter<File>,
    offset: &mut u64,
) -> Result<()> {
    if *block_docs == 0 {
        return Ok(());
    }
    let comp = zstd::stream::encode_all(&block[..], 6).context("zstd encode block")?;
    idx.write_all(&offset.to_le_bytes())?;
    out.write_all(&(comp.len() as u32).to_le_bytes())?;
    out.write_all(&(block.len() as u32).to_le_bytes())?;
    out.write_all(&comp)?;
    *offset += 8 + comp.len() as u64;
    block.clear();
    *block_docs = 0;
    Ok(())
}
