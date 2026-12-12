# Public benchmark

`scripts/bench_public.py` builds a reproducible benchmark from a public
Wikipedia dump. The dataset is downloaded or streamed at runtime and is not
stored in the repository.

## Dataset

- English Wikipedia pages-articles dump, first eight multistream parts.
- XML pages are converted to JSONL with `id`, `title`, `title_ngram`, `body`
  and `url`; `body` is truncated to 4 000 characters for the 1M run.
- The dump parts are downloaded with two workers and retried on HTTP 429.

## Schema

```toml
[index]
name = "wikipedia"
default_text_fields = ["title"]
display_fields = ["title", "url"]

[[fields]]
name = "id"
type = "exact"
normalizer = "lower"

[[fields]]
name = "title"
type = "text"
normalizer = "ascii_fold"

[[fields]]
name = "title_ngram"
type = "trigram"
normalizer = "ascii_fold"

[[fields]]
name = "url"
type = "exact"
normalizer = "lower"
```

`body` is stored in the document store but is not indexed in this benchmark:
the workload focuses on exact lookup and BM25 title ranking. A schema with
`body` as `text` or `trigram` is supported by the engine.

## Queries

The script samples documents and generates:

- exact IDs and URLs;
- title token queries (BM25);
- title substrings of at least 8 characters (verified trigram);
- title prefixes (verified trigram).

It starts a local API, sends HTTP requests, and reports p50/p95/p99, index
size, build time, ingest time and peak RSS.

## Run

```bash
# 20k-page smoke run
python3 scripts/bench_public.py --max-pages 20000

# 1M-page run, reusing downloaded parts if present
python3 scripts/bench_public.py \
  --max-pages 1000000 \
  --dump-parts \
  https://dumps.wikimedia.org/enwiki/latest/enwiki-latest-pages-articles-multistream1.xml-p1p41242.bz2 \
  https://dumps.wikimedia.org/enwiki/latest/enwiki-latest-pages-articles-multistream2.xml-p41243p151573.bz2 \
  https://dumps.wikimedia.org/enwiki/latest/enwiki-latest-pages-articles-multistream3.xml-p151574p311329.bz2 \
  https://dumps.wikimedia.org/enwiki/latest/enwiki-latest-pages-articles-multistream4.xml-p311330p558391.bz2 \
  https://dumps.wikimedia.org/enwiki/latest/enwiki-latest-pages-articles-multistream5.xml-p558392p958045.bz2 \
  https://dumps.wikimedia.org/enwiki/latest/enwiki-latest-pages-articles-multistream6.xml-p958046p1483661.bz2 \
  https://dumps.wikimedia.org/enwiki/latest/enwiki-latest-pages-articles-multistream7.xml-p1483662p2134111.bz2 \
  https://dumps.wikimedia.org/enwiki/latest/enwiki-latest-pages-articles-multistream8.xml-p2134112p2936260.bz2 \
  --max-body-chars 4000 \
  --work /path/with/space/catchword-1m

# Re-run only the query workload on an existing index
python3 scripts/bench_public.py --reuse --max-pages 1000000 \
  --work /path/with/space/catchword-1m
```

Output is written under the selected `--work` directory (`benchmarks/` is
gitignored).

## Reference run: 1M pages

Measured on the author's machine with **1 000 000 English Wikipedia pages**
(public multistream dump, not stored in the repository):

| Metric | Value |
|---|---:|
| Pages indexed | 1 000 000 |
| JSONL records | 2.08 GB |
| Ingest | 37.44 s |
| Build | 57.89 s |
| Index size | 915.9 MB |
| Ingest peak RSS | 153.9 MB |
| Build peak RSS | 248.5 MB |
| Server RSS | 46.0 MB |
| Server peak RSS | 50.0 MB |
| Exact ID p95 | 0.447 ms |
| Exact URL p95 | 0.450 ms |
| Title token p95 | 2.55 ms |
| Title substring p95 | 2.90 ms |
| Title prefix p95 | 2.43 ms |

The latency table is the **warm** pass: the query workload was run a second
time on the same index, with the OS page cache warm. The first pass after a
fresh build/server start had colder page-cache behaviour and reached roughly
40–50 ms p95 on the common prefixes (and up to ~87 ms for a few very common
title terms), despite five warm-up requests. Treat the first-pass numbers as a
cold-cache hint, not a controlled drop-caches measurement.

Hardware: AMD Ryzen 5 5600 (6 cores / 12 threads), 32 GB RAM, Linux 7.3,
SATA/TOSHIBA 4 TB workspace. Latency is HTTP end-to-end on a warm process.
These numbers are hardware- and workload-dependent; run the script to
reproduce them.

## Comparison

See [comparison.md](comparison.md) for SQLite FTS5 and Tantivy on the same
1M-title corpus.
