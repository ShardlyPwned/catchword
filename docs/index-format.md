# Index format

All integers are little-endian.

## Manifest

```json
{
  "format": "catchword-index-v2",
  "version": 2,
  "doc_count": 0,
  "docs_path": "docs.dat",
  "docs_index": "docs.idx",
  "schema": {"index": {}, "fields": []},
  "exact": {"id": "exact/id.sqex"},
  "text": {"title": {"dictionary": "text/title/dictionary.bin", "postings": "text/title/postings.bin", "lengths": "text/title/lengths.bin"}},
  "trigram": {"body": {"dictionary": "trigram/body/dictionary.bin", "postings": "trigram/body/postings.bin", "verify_data": "trigram/body/verify.dat", "verify_index": "trigram/body/verify.idx"}}
}
```

## Document store

`docs.dat`:

```
16-byte header: "CWDOC03\0" + doc_count u64
blocks:
  compressed_len u32
  raw_len u32
  zstd frame of 64 JSON lines
```

`docs.idx`: one u64 offset per block.

## Exact index

```
64-byte header:
  magic "CWEXA01\0"
  table_size u64
  key_count u64
  postings_count u64
  postings_start u64
table: table_size * 16 bytes
  hash u64
  value u32
  count u32
postings: postings_count * u32
```

`value` is a document ID when `count == 1`; otherwise it is a byte offset in
the postings array.

## Trigram index

```
16-byte header: "CWTRG01\0" + entry_count u64
entry: key[3] + pad[1] + offset u64 + count u32
postings: count * u32
```

Verification values:

```
verify.dat:
  16-byte header: "CWVER01\0" + doc_count u64
  payload: normalized values, 0x1f between multiple values
verify.idx:
  16-byte header: "CWVIDX1\0" + offset_count u64
  offsets: offset_count * u64, relative to the payload
```

`offset_count` is `doc_count + 1`; document `i` spans `offsets[i]..offsets[i+1]`.
This lets wildcard verification run without reading compressed documents.

## Token index

```
16-byte header: "CWTOK02\0" + entry_count u64
entry: hash u64 + offset u64 + count u32 + pad u32
postings: count * (doc_id u32 + term_frequency u32)
```

## Text lengths

```
16-byte header: "CWLEN01\0" + doc_count u64
lengths: doc_count * u32
```

BM25 uses these lengths plus the postings' term frequencies and the dictionary
document frequencies.
