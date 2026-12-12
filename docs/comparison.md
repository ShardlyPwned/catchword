# Engine comparison

`scripts/bench_compare.py` compares Catchword, SQLite FTS5 and Tantivy on the
same JSONL corpus and the same query set. It is deliberately narrow: exact ID
lookup and BM25 title search. All three engines are measured in-process, so the
numbers do not include HTTP or CLI overhead.

## Method

- Corpus: `id` and `title` from a public Wikipedia dump, one document per line.
  1 000 000 titles, 49.1 MB JSONL.
- Catchword: `id` as `exact`, `title` as `text` with `ascii_fold`. Build time
  includes the CLI ingest and index-build steps.
- SQLite: `docs(id PRIMARY KEY, title)` plus an FTS5 external-content table
  using `unicode61 remove_diacritics 2`.
- Tantivy: `id` as `STRING | STORED`, `title` as `TEXT | STORED`.
- Queries: the first token of 50 sampled titles, and 50 exact IDs.
- Limit: 10 results; five warm-up queries before measurement.
- Latency: p50/p95/p99 of query-only time inside a warm process.
- Index size: on-disk size of the engine's index directory or database.

The comparison uses title-only indexes. Catchword's document store, trigram
verification and snippet generation are not exercised here; they are measured
separately by `scripts/bench_public.py`.

## Results: 1M titles

| Engine | Build | Index | Title p50 | Title p95 | Exact p50 | Exact p95 |
|---|---:|---:|---:|---:|---:|---:|
| Catchword | 5.36 s | 108.6 MB | 0.036 ms | 0.050 ms | 0.033 ms | 0.049 ms |
| SQLite FTS5 | 3.68 s | 75.5 MB | 0.071 ms | 0.278 ms | 0.019 ms | 0.026 ms |
| Tantivy | 5.66 s | 52.2 MB | 0.011 ms | 0.063 ms | 0.003 ms | 0.023 ms |

Catchword's BM25 title query is faster than SQLite FTS5 at p95 and close to
Tantivy, with a larger index because it stores a document store and a
schema-driven exact index. Exact lookup is slower than SQLite/Tantivy but
remains sub-0.1 ms.

These are single-machine, warm-process numbers, not a universal ranking. Use
the harness on your corpus before choosing an engine.

## Reproduce

```bash
cargo build --release
cargo build --release --manifest-path tools/tantivy_bench/Cargo.toml
python3 scripts/bench_compare.py \
  --records /path/to/records.jsonl \
  --work /path/to/compare-work
```

The script writes `comparison.json`.
