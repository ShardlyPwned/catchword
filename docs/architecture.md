# Architecture

## Schema

`Schema` is loaded from TOML and embedded in every segment manifest. A field
declares its name, index type and normalizer:

```toml
[[fields]]
name = "title"
type = "text"
normalizer = "ascii_fold"
```

The engine has no built-in domain fields. Documents are arbitrary JSON objects.

## Ingestion

JSONL and CSV are read into a canonical record:

```json
{"doc_id":0,"source_file":"...","source_record":1,"fields":{"title":"..."}}
```

`fields` is the user document. Ingestion is streaming, counts rejects and
deduplicates by a content hash when enabled.

## Segments

A segment contains:

- compressed documents (`docs.dat`, `docs.idx`);
- exact hash indexes (`exact/`);
- token indexes (`text/`);
- trigram indexes (`trigram/`);
- a `manifest.json`.

Segments are immutable. A collection maps global document IDs to segment
bases. New batches become new segments; the collection is updated atomically.

## Indexes

### Exact

Open-addressing hash table, 16-byte entries, 4 KiB aligned. Single-document
values store the document ID inline; multi-document values use postings. One
4 KiB read resolves the bucket for most lookups.

### Text

Tokenized inverted index. Tokens are hashed and stored in a sorted dictionary;
postings are `(doc_id, term_frequency)` pairs. A per-field `lengths.bin` stores
the token count of every document, allowing BM25 scoring without fetching the
document store.

### Trigram

Sorted 3-byte dictionary plus postings. The query picks the rarest grams and
intersects candidates. Verification uses a compact `verify.dat`/`verify.idx`
store containing each document's normalized field value, so a substring query
never decompresses the source document. The store is memory-resident up to
256 MiB and falls back to positional file reads for larger fields.

## Document store

Documents are JSON lines grouped into blocks of 64, compressed with zstd.
The offset table has one entry per block. Retrieval reads one block and
decompresses it.

## Query engine

The parser extracts `field:value` terms and bare terms. Exact fields act as
hash-lookup filters. Text fields are scored with BM25 over `(doc_id, tf)` and
document lengths; multiple terms are combined with OR semantics and summed
scores. Trigram fields use gram intersections and the compact verify store.
Filters are intersected with the ranked text candidates, then results are
sorted by score and document ID. The top records are fetched from the document
store and receive an HTML-safe snippet with `<mark>` highlights.

## API and UI

Axum serves `/`, `/health`, `/search`, `/record/{id}`, `/schema`, `/benchmark`,
`/stats`, `/sources` and `POST /reload`. The search UI is a static page embedded
in the binary. The engine can be reloaded from the collection manifest without
restarting the process.
