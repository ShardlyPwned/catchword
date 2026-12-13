# Catchword

Catchword is a small search engine for JSONL and CSV files. You describe your
fields in a TOML schema, build an index on disk, and query it from the command
line or a local HTTP API. There is no external service to run and no data leaves
the machine.

I wrote it because I wanted exact lookup, BM25 text search and substring search
in one binary, without running Elasticsearch or handing the data to someone
else. It is intentionally a single-node tool.

The project is alpha. The index format is versioned and will change.

## What it does

- Exact indexes for IDs, categories, dates and other low-cardinality values.
- BM25 text search with per-document lengths and term frequencies.
- Trigram indexes for substring and wildcard queries.
- A compact verify store, so substring queries do not decompress documents.
- zstd-compressed document blocks with random access.
- Immutable segments and a collection manifest for incremental ingestion.
- CLI, a small HTTP API and an embedded web UI.
- JSONL and CSV input. No built-in domain fields.

## Build

```bash
cargo build --release
cargo test
```

The binary is `target/release/catchword`.

## Schema

A schema is a TOML file. Each field has a name, a type and an optional
normalizer:

```toml
[index]
name = "documents"
default_text_fields = ["title"]
display_fields = ["title", "url", "category"]

[[fields]]
name = "id"
type = "exact"
normalizer = "lower"

[[fields]]
name = "title"
type = "text"
normalizer = "ascii_fold"

[[fields]]
name = "body"
type = "trigram"
normalizer = "ascii_fold"

[[fields]]
name = "url"
type = "exact"
normalizer = "lower"

[[fields]]
name = "category"
type = "exact"
normalizer = "lower"
```

There are three field types:

| Type | Used for |
|---|---|
| `exact` | IDs, categories, dates, enums |
| `text` | tokenized prose, names, tags |
| `trigram` | substring and wildcard search |

The normalizers are `none`, `trim`, `lower`, `ascii_fold`, `collapse_ws`,
`digits` and `date`.

## Quick start

```bash
mkdir -p sources

cat > schema.toml <<'TOML'
[index]
name = "demo"
default_text_fields = ["title"]
display_fields = ["title", "body"]

[[fields]]
name = "id"
type = "exact"
normalizer = "lower"

[[fields]]
name = "title"
type = "text"
normalizer = "ascii_fold"

[[fields]]
name = "body"
type = "trigram"
normalizer = "ascii_fold"
TOML

cat > sources/docs.jsonl <<'JSONL'
{"id":"doc-1","title":"Hello World","body":"the quick brown fox"}
{"id":"doc-2","title":"Rust Search","body":"a fast local index"}
JSONL

./target/release/catchword ingest sources --out index/staging
./target/release/catchword index build \
  --records index/staging/records.jsonl \
  --out index/current

./target/release/catchword --index index/current search 'title:Hello'
./target/release/catchword --index index/current search 'body:*brown fox*'
./target/release/catchword --index index/current search 'Hello'
```

The table output includes a BM25 score, the document ID and a highlighted
snippet. `--format json` and `--format csv` are also available.

## Query syntax

- `field:value` applies to the field's type: exact for `exact`, tokenized and
  ranked for `text`, substring for `trigram`.
- `field:prefix*`, `field:*substring*` and `field:a?c` use the trigram index.
- `title:"hello world"` keeps the quoted value together.
- Bare terms search `default_text_fields`.

Text terms use BM25 and OR semantics. A document matching more terms, or a
rarer term, scores higher. Exact and trigram terms act as filters. For example,
`category:news Hello` ranks `Hello` matches inside `news` only.

A text term that matches nothing makes the query return nothing. It does not
fall back to the exact filters.

## HTTP API and UI

```bash
./target/release/catchword --index index/current serve --bind 127.0.0.1:1337
```

Open `http://127.0.0.1:1337/` for the search UI. It shows scores, snippets,
facets from the current result page and a benchmark tab.

| Endpoint | Description |
|---|---|
| `GET /` | search UI |
| `GET /health` | status and document count |
| `GET /search?q=...&limit=20` | ranked results, scores, snippets and records |
| `GET /search?...&records=false` | IDs and scores only |
| `GET /record/{id}` | one full record |
| `GET /schema` | embedded schema and document count |
| `GET /benchmark` | reference benchmark report |
| `GET /stats` | index statistics |
| `GET /sources` | source files |
| `POST /reload` | reload the collection |

The server binds to loopback by default and has no authentication. Do not expose
it directly to the internet.

## Incremental segments

An index is a collection of immutable segments. Register the segment that is
already built, then add new ones:

```bash
./target/release/catchword --index index index add --segment index/current
./target/release/catchword --index index ingest new.jsonl --segment seg-001
curl -X POST http://127.0.0.1:1337/reload
```

## How it works

Exact indexes are open-addressing hash tables. Text indexes store a sorted
dictionary and `(doc_id, term_frequency)` postings, plus a file of document
lengths for BM25. Trigram indexes store a sorted 3-byte dictionary and doc ID
postings. The verify store keeps the normalized field values next to the
trigram index, so a wildcard query can check candidates without reading a
compressed document.

Documents are grouped into blocks of 64 JSON lines and compressed with zstd.
The offset table has one entry per block. A lookup reads one block and
decompresses it.

The query parser splits `field:value` terms. Exact and trigram terms produce
document sets. Text terms produce BM25 scores. The sets are intersected, the
remaining documents are sorted by score, and the top records are fetched and
snippet-highlighted.

More detail is in [docs/architecture.md](docs/architecture.md) and
[docs/index-format.md](docs/index-format.md).

## Benchmarks

`scripts/bench_public.py` builds a reproducible index from a public Wikipedia
dump. The dump is downloaded or streamed at runtime and is not stored in the
repository.

On 1,000,000 English Wikipedia pages (title-only index, body stored but not
indexed), on an AMD Ryzen 5 5600 with 32 GB RAM:

| Metric | Value |
|---|---:|
| Ingest | 37.4 s |
| Build | 57.9 s |
| Index | 915.9 MB |
| Build peak RSS | 248.5 MB |
| Server peak RSS | 50.0 MB |
| Exact ID p95 | 0.45 ms |
| Exact URL p95 | 0.45 ms |
| Title BM25 p95 | 2.55 ms |
| Substring p95 | 2.90 ms |
| Prefix p95 | 2.43 ms |

Those latencies are warm-cache HTTP numbers. The first pass after a fresh
server start is slower on very common prefixes, around 40 to 50 ms p95 in my
run. I did not do a controlled drop-caches measurement.

The comparison harness uses the same 1M titles and the same in-process query
set for SQLite FTS5, Tantivy and Catchword:

| Engine | Build | Index | Title p95 | Exact p95 |
|---|---:|---:|---:|---:|
| Catchword | 5.36 s | 108.6 MB | 0.050 ms | 0.049 ms |
| SQLite FTS5 | 3.68 s | 75.5 MB | 0.278 ms | 0.026 ms |
| Tantivy | 5.66 s | 52.2 MB | 0.063 ms | 0.023 ms |

This is one corpus, one machine and a narrow workload. Catchword is competitive
on BM25 title search and slower on exact lookup. SQLite and Tantivy have much
more mature ecosystems. Run the harness on your own data before choosing.

See [docs/benchmark.md](docs/benchmark.md) and
[docs/comparison.md](docs/comparison.md) for the commands and caveats.

## Development

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

The integration tests build small indexes and check exact, text, trigram,
multi-segment, BM25 ranking, snippets and verify-store false positives.

## Limitations

- Single node, single process. No replication or distributed search.
- Phrase queries with positions are not implemented.
- Facets in the UI come from the current result page, not global counts.
- No authentication. Keep the API on loopback.
- The index format is still changing.

## License

MIT. See [LICENSE](LICENSE).
