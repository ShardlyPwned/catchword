use crate::engine::docstore::DocStore;
use crate::engine::manifest::{Manifest, TokenPaths, TrigramPaths};
use crate::model::Record;
use crate::normalize;
use crate::schema::{FieldType, Schema};
use anyhow::Result;
use serde::Serialize;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use xxhash_rust::xxh3::xxh3_64;

const EXACT_MAGIC: &[u8; 8] = b"CWEXA01\0";
const EXACT_HEADER: usize = 64;
const EXACT_ENTRY: usize = 16;
const TRI_MAGIC: &[u8; 8] = b"CWTRG01\0";
const TOK_MAGIC: &[u8; 8] = b"CWTOK02\0";
const LEN_MAGIC: &[u8; 8] = b"CWLEN01\0";
const VERIFY_DATA_MAGIC: &[u8; 8] = b"CWVER01\0";
const VERIFY_INDEX_MAGIC: &[u8; 8] = b"CWVIDX1\0";
const VALUE_SEPARATOR: u8 = 0x1f;

#[derive(Clone, Copy, Default)]
struct ExEntry {
    hash: u64,
    value: u32,
    count: u32,
}

#[derive(Serialize)]
pub struct BuildReport {
    pub docs: u64,
    pub exact: Vec<FieldBuild>,
    pub text: Vec<TextBuild>,
    pub trigram: Vec<TextBuild>,
    pub build_ms: u128,
    pub index_bytes: u64,
}

#[derive(Serialize)]
pub struct FieldBuild {
    pub field: String,
    pub keys: u64,
    pub postings: u64,
    pub file_bytes: u64,
}

#[derive(Serialize)]
pub struct TextBuild {
    pub field: String,
    pub terms: u64,
    pub postings: u64,
    pub dictionary_bytes: u64,
    pub postings_bytes: u64,
    pub lengths_bytes: u64,
    pub verify_bytes: u64,
}

pub struct BuildOptions {
    pub records: PathBuf,
    pub out_dir: PathBuf,
    pub schema: Schema,
}

pub fn build(opts: &BuildOptions) -> Result<BuildReport> {
    let t0 = std::time::Instant::now();
    let out = &opts.out_dir;
    fs::create_dir_all(out.join("exact"))?;
    fs::create_dir_all(out.join("text"))?;
    fs::create_dir_all(out.join("trigram"))?;
    let docs_path = out.join("docs.dat");
    let docs_index = out.join("docs.idx");
    let docs = DocStore::build(&opts.records, &docs_path, &docs_index)?;

    let fields = &opts.schema.fields;
    let mut exact_pairs: Vec<Vec<(u64, u32)>> = fields.iter().map(|_| Vec::new()).collect();
    let mut text_pairs: Vec<Vec<(u64, u32, u32)>> = fields.iter().map(|_| Vec::new()).collect();
    let mut text_lengths: Vec<Vec<u32>> = fields.iter().map(|_| Vec::new()).collect();
    let mut tri_pairs: Vec<Vec<([u8; 3], u32)>> = fields.iter().map(|_| Vec::new()).collect();
    let mut verify: Vec<Option<VerifyWriter>> = fields
        .iter()
        .map(|field| -> Result<Option<VerifyWriter>> {
            if field.kind != FieldType::Trigram {
                return Ok(None);
            }
            let dir = out.join("trigram").join(&field.name);
            fs::create_dir_all(&dir)?;
            Ok(Some(VerifyWriter::create(
                &dir.join("verify.dat"),
                &dir.join("verify.idx"),
                docs,
            )?))
        })
        .collect::<Result<Vec<_>>>()?;

    let f = File::open(&opts.records)?;
    let mut r = BufReader::with_capacity(1 << 20, f);
    let mut line = Vec::new();
    let mut doc_index = 0u64;
    loop {
        line.clear();
        if r.read_until(b'\n', &mut line)? == 0 {
            break;
        }
        let rec: Record = serde_json::from_slice(&line)?;
        anyhow::ensure!(
            rec.doc_id == doc_index,
            "doc_id {} != expected {}",
            rec.doc_id,
            doc_index
        );
        let doc = rec.doc_id as u32;
        for (fi, field) in fields.iter().enumerate() {
            let vals = rec.normalized(field);
            match field.kind {
                FieldType::Exact => {
                    for v in &vals {
                        exact_pairs[fi].push((xxh3_64(v.as_bytes()) | 1, doc));
                    }
                }
                FieldType::Text => {
                    let mut length = 0u32;
                    for v in &vals {
                        for t in normalize::tokenize(v) {
                            length += 1;
                            text_pairs[fi].push((xxh3_64(t.as_bytes()) | 1, doc, 1));
                        }
                    }
                    text_lengths[fi].push(length);
                }
                FieldType::Trigram => {
                    if let Some(vw) = verify[fi].as_mut() {
                        vw.start_doc();
                        vw.write_values(&vals)?;
                    }
                    for v in &vals {
                        let b = v.as_bytes();
                        for w in b.windows(3) {
                            tri_pairs[fi].push(([w[0], w[1], w[2]], doc));
                        }
                    }
                }
            }
        }
        doc_index += 1;
    }
    anyhow::ensure!(
        doc_index == docs,
        "records read {} != docs {}",
        doc_index,
        docs
    );

    let mut verify_bytes: Vec<u64> = fields.iter().map(|_| 0).collect();
    for (fi, writer) in verify.iter_mut().enumerate() {
        if let Some(w) = writer.take() {
            verify_bytes[fi] = w.finish()?;
        }
    }

    let mut exact = Vec::new();
    let mut text = Vec::new();
    let mut trigram = Vec::new();
    for (fi, field) in fields.iter().enumerate() {
        match field.kind {
            FieldType::Exact => {
                let p = out.join("exact").join(format!("{}.sqex", field.name));
                exact.push(write_exact(&mut exact_pairs[fi], &p, &field.name)?);
            }
            FieldType::Text => {
                let dir = out.join("text").join(&field.name);
                fs::create_dir_all(&dir)?;
                text.push(write_token(
                    &mut text_pairs[fi],
                    &text_lengths[fi],
                    &dir,
                    &field.name,
                )?);
            }
            FieldType::Trigram => {
                let dir = out.join("trigram").join(&field.name);
                fs::create_dir_all(&dir)?;
                trigram.push(write_trigram(
                    &mut tri_pairs[fi],
                    &dir,
                    &field.name,
                    verify_bytes[fi],
                )?);
            }
        }
    }

    let report = BuildReport {
        docs,
        exact,
        text,
        trigram,
        build_ms: t0.elapsed().as_millis(),
        index_bytes: dir_size(out)?,
    };
    let mut exact_map = std::collections::BTreeMap::new();
    let mut text_map = std::collections::BTreeMap::new();
    let mut tri_map = std::collections::BTreeMap::new();
    for f in &opts.schema.fields {
        match f.kind {
            FieldType::Exact => {
                exact_map.insert(f.name.clone(), format!("exact/{}.sqex", f.name));
            }
            FieldType::Text => {
                text_map.insert(
                    f.name.clone(),
                    TokenPaths {
                        dictionary: format!("text/{}/dictionary.bin", f.name),
                        postings: format!("text/{}/postings.bin", f.name),
                        lengths: format!("text/{}/lengths.bin", f.name),
                    },
                );
            }
            FieldType::Trigram => {
                tri_map.insert(
                    f.name.clone(),
                    TrigramPaths {
                        dictionary: format!("trigram/{}/dictionary.bin", f.name),
                        postings: format!("trigram/{}/postings.bin", f.name),
                        verify_data: format!("trigram/{}/verify.dat", f.name),
                        verify_index: format!("trigram/{}/verify.idx", f.name),
                    },
                );
            }
        }
    }
    let manifest = Manifest {
        format: "catchword-index-v2".into(),
        version: 2,
        created_at: crate::util::now_epoch(),
        doc_count: docs,
        docs_path: "docs.dat".into(),
        docs_index: "docs.idx".into(),
        schema: opts.schema.clone(),
        exact: exact_map,
        text: text_map,
        trigram: tri_map,
        build: serde_json::to_value(&report)?,
    };
    manifest.save(out)?;
    Ok(report)
}

fn write_exact(pairs: &mut [(u64, u32)], path: &Path, field: &str) -> Result<FieldBuild> {
    pairs.sort_unstable();
    let unique = 1 + pairs.windows(2).filter(|w| w[0].0 != w[1].0).count();
    let table_size = (unique.max(16) * 3 / 2).next_power_of_two();
    let mut entries = vec![ExEntry::default(); table_size];
    let mut postings: Vec<u32> = Vec::new();
    let mut keys = 0u64;
    let mut i = 0usize;
    while i < pairs.len() {
        let h = pairs[i].0;
        let mut j = i + 1;
        while j < pairs.len() && pairs[j].0 == h {
            j += 1;
        }
        let count = (j - i) as u32;
        let first = pairs[i].1;
        let offset = (postings.len() * 4) as u32;
        if count > 1 {
            for &(_, d) in &pairs[i..j] {
                postings.push(d);
            }
        }
        let mut idx = (h as usize) & (table_size - 1);
        while entries[idx].hash != 0 {
            idx = (idx + 1) & (table_size - 1);
        }
        entries[idx] = ExEntry {
            hash: h,
            value: if count == 1 { first } else { offset },
            count,
        };
        keys += 1;
        i = j;
    }
    let mut w = BufWriter::with_capacity(1 << 20, File::create(path)?);
    let mut h = [0u8; EXACT_HEADER];
    h[..8].copy_from_slice(EXACT_MAGIC);
    h[8..16].copy_from_slice(&(table_size as u64).to_le_bytes());
    h[16..24].copy_from_slice(&keys.to_le_bytes());
    h[24..32].copy_from_slice(&(postings.len() as u64).to_le_bytes());
    h[32..40].copy_from_slice(&((EXACT_HEADER + table_size * EXACT_ENTRY) as u64).to_le_bytes());
    w.write_all(&h)?;
    for e in &entries {
        w.write_all(&e.hash.to_le_bytes())?;
        w.write_all(&e.value.to_le_bytes())?;
        w.write_all(&e.count.to_le_bytes())?;
    }
    for p in &postings {
        w.write_all(&p.to_le_bytes())?;
    }
    w.flush()?;
    Ok(FieldBuild {
        field: field.to_string(),
        keys,
        postings: postings.len() as u64,
        file_bytes: fs::metadata(path)?.len(),
    })
}

fn write_trigram(
    pairs: &mut [([u8; 3], u32)],
    dir: &Path,
    field: &str,
    verify_bytes: u64,
) -> Result<TextBuild> {
    pairs.sort_unstable();
    let postings_path = dir.join("postings.bin");
    let mut postings = BufWriter::with_capacity(1 << 20, File::create(&postings_path)?);
    let mut dict: Vec<([u8; 3], u64, u32)> = Vec::new();
    let mut count = 0u64;
    let mut i = 0usize;
    while i < pairs.len() {
        let tri = pairs[i].0;
        let mut j = i + 1;
        while j < pairs.len() && pairs[j].0 == tri {
            j += 1;
        }
        let offset = count * 4;
        let mut last = None;
        let mut n = 0u32;
        for &(_, doc) in &pairs[i..j] {
            if last == Some(doc) {
                continue;
            }
            last = Some(doc);
            postings.write_all(&doc.to_le_bytes())?;
            n += 1;
            count += 1;
        }
        dict.push((tri, offset, n));
        i = j;
    }
    postings.flush()?;
    let dict_path = dir.join("dictionary.bin");
    let mut dw = BufWriter::new(File::create(&dict_path)?);
    let mut h = [0u8; 16];
    h[..8].copy_from_slice(TRI_MAGIC);
    h[8..16].copy_from_slice(&(dict.len() as u64).to_le_bytes());
    dw.write_all(&h)?;
    for (tri, offset, n) in &dict {
        dw.write_all(tri)?;
        dw.write_all(&[0u8])?;
        dw.write_all(&offset.to_le_bytes())?;
        dw.write_all(&n.to_le_bytes())?;
    }
    dw.flush()?;
    Ok(TextBuild {
        field: field.to_string(),
        terms: dict.len() as u64,
        postings: count,
        dictionary_bytes: fs::metadata(&dict_path)?.len(),
        postings_bytes: fs::metadata(&postings_path)?.len(),
        lengths_bytes: 0,
        verify_bytes,
    })
}

fn write_token(
    pairs: &mut [(u64, u32, u32)],
    lengths: &[u32],
    dir: &Path,
    field: &str,
) -> Result<TextBuild> {
    pairs.sort_unstable();
    let postings_path = dir.join("postings.bin");
    let mut postings = BufWriter::with_capacity(1 << 20, File::create(&postings_path)?);
    let mut dict: Vec<(u64, u64, u32)> = Vec::new();
    let mut count = 0u64;
    let mut i = 0usize;
    while i < pairs.len() {
        let h = pairs[i].0;
        let mut j = i + 1;
        while j < pairs.len() && pairs[j].0 == h {
            j += 1;
        }
        let offset = count * 8;
        let mut n = 0u32;
        let mut k = i;
        while k < j {
            let doc = pairs[k].1;
            let mut tf = 0u32;
            while k < j && pairs[k].1 == doc {
                tf += pairs[k].2;
                k += 1;
            }
            postings.write_all(&doc.to_le_bytes())?;
            postings.write_all(&tf.to_le_bytes())?;
            n += 1;
            count += 1;
        }
        dict.push((h, offset, n));
        i = j;
    }
    postings.flush()?;
    let dict_path = dir.join("dictionary.bin");
    let mut dw = BufWriter::new(File::create(&dict_path)?);
    let mut h = [0u8; 16];
    h[..8].copy_from_slice(TOK_MAGIC);
    h[8..16].copy_from_slice(&(dict.len() as u64).to_le_bytes());
    dw.write_all(&h)?;
    for (hash, offset, n) in &dict {
        dw.write_all(&hash.to_le_bytes())?;
        dw.write_all(&offset.to_le_bytes())?;
        dw.write_all(&n.to_le_bytes())?;
        dw.write_all(&0u32.to_le_bytes())?;
    }
    dw.flush()?;

    let lengths_path = dir.join("lengths.bin");
    let mut lw = BufWriter::new(File::create(&lengths_path)?);
    let mut lh = [0u8; 16];
    lh[..8].copy_from_slice(LEN_MAGIC);
    lh[8..16].copy_from_slice(&(lengths.len() as u64).to_le_bytes());
    lw.write_all(&lh)?;
    for len in lengths {
        lw.write_all(&len.to_le_bytes())?;
    }
    lw.flush()?;

    Ok(TextBuild {
        field: field.to_string(),
        terms: dict.len() as u64,
        postings: count,
        dictionary_bytes: fs::metadata(&dict_path)?.len(),
        postings_bytes: fs::metadata(&postings_path)?.len(),
        lengths_bytes: fs::metadata(&lengths_path)?.len(),
        verify_bytes: 0,
    })
}

struct VerifyWriter {
    data: BufWriter<File>,
    data_path: PathBuf,
    index_path: PathBuf,
    offsets: Vec<u64>,
    data_len: u64,
}

impl VerifyWriter {
    fn create(data_path: &Path, index_path: &Path, doc_count: u64) -> Result<Self> {
        let mut data = BufWriter::new(File::create(data_path)?);
        data.write_all(VERIFY_DATA_MAGIC)?;
        data.write_all(&doc_count.to_le_bytes())?;
        Ok(Self {
            data,
            data_path: data_path.to_path_buf(),
            index_path: index_path.to_path_buf(),
            offsets: Vec::with_capacity(doc_count as usize + 1),
            data_len: 0,
        })
    }

    fn start_doc(&mut self) {
        self.offsets.push(self.data_len);
    }

    fn write_values(&mut self, values: &[String]) -> Result<()> {
        for (i, value) in values.iter().enumerate() {
            if i > 0 {
                self.data.write_all(&[VALUE_SEPARATOR])?;
                self.data_len += 1;
            }
            self.data.write_all(value.as_bytes())?;
            self.data_len += value.len() as u64;
        }
        Ok(())
    }

    fn finish(mut self) -> Result<u64> {
        self.offsets.push(self.data_len);
        self.data.flush()?;

        let mut idx = BufWriter::new(File::create(&self.index_path)?);
        idx.write_all(VERIFY_INDEX_MAGIC)?;
        idx.write_all(&(self.offsets.len() as u64).to_le_bytes())?;
        for offset in &self.offsets {
            idx.write_all(&offset.to_le_bytes())?;
        }
        idx.flush()?;
        Ok(fs::metadata(&self.data_path)?.len() + fs::metadata(&self.index_path)?.len())
    }
}

fn dir_size(p: &Path) -> Result<u64> {
    let mut total = 0;
    for e in fs::read_dir(p)? {
        let e = e?;
        let m = e.metadata()?;
        if m.is_dir() {
            total += dir_size(&e.path())?;
        } else {
            total += m.len();
        }
    }
    Ok(total)
}
