# Changelog

## v0.1.0

Initial public release.

- Schema-driven exact, text and trigram indexes for JSONL/CSV documents.
- BM25 ranking for text fields, with per-document lengths and term frequencies.
- HTML-safe snippets with `<mark>` highlighting.
- Compact trigram verification store; substring queries no longer decompress
  source documents.
- Immutable segments and a collection manifest for incremental ingestion.
- zstd block-compressed document store.
- CLI, HTTP API and embedded web UI.
- Public Wikipedia benchmark harness, including streamed 1M-page runs.
- Reference 1M-page run: 915.9 MB index, 57.9 s build, 2.9 ms p95 substring.
- SQLite FTS5 and Tantivy comparison harness; 1M-title results in
  `docs/comparison.md`.
