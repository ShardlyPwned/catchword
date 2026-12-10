#!/usr/bin/env python3
"""Compare Catchword, SQLite FTS5 and Tantivy on the same title corpus.

The comparison is intentionally narrow: exact ID lookup and BM25 title search.
It uses the same JSONL records and the same query set for each engine.
"""
import argparse
import json
import os
import sqlite3
import statistics
import subprocess
import sys
import time

SCHEMA = """[index]
name = "compare"
default_text_fields = ["title"]
display_fields = ["title"]

[[fields]]
name = "id"
type = "exact"
normalizer = "lower"

[[fields]]
name = "title"
type = "text"
normalizer = "ascii_fold"
"""


def run(cmd, **kw):
    print("+", " ".join(cmd), file=sys.stderr)
    subprocess.run(cmd, check=True, **kw)


def pct(values, p):
    values = sorted(values)
    return values[min(len(values) - 1, int(round((len(values) - 1) * p)))]


def latencies(values):
    return {
        "n": len(values),
        "p50_ms": round(pct(values, 0.5), 3),
        "p95_ms": round(pct(values, 0.95), 3),
        "p99_ms": round(pct(values, 0.99), 3),
        "mean_ms": round(statistics.fmean(values), 3),
    }


def dir_size(path):
    total = 0
    for dirpath, _dirnames, filenames in os.walk(path):
        for name in filenames:
            total += os.path.getsize(os.path.join(dirpath, name))
    return total


def load_sample(records, limit=300):
    sample = []
    with open(records) as f:
        for line in f:
            if len(sample) >= limit:
                break
            sample.append(json.loads(line))
    return sample


def make_corpus(records, out):
    n = 0
    with open(records) as f, open(out, "w") as g:
        for line in f:
            o = json.loads(line)
            if "id" not in o or "title" not in o:
                continue
            g.write(json.dumps({"id": str(o["id"]), "title": str(o["title"])}) + "\n")
            n += 1
    return n


def make_queries(sample, out, limit):
    queries = []
    for d in sample[:50]:
        title = d["title"].strip()
        first = title.split()[0] if title.split() else title
        queries.append({"cat": "title", "q": first})
        queries.append({"cat": "exact_id", "q": str(d["id"])})
    with open(out, "w") as f:
        for q in queries:
            f.write(json.dumps(q) + "\n")
    return queries


def build_catchword(binary, corpus, work):
    root = os.path.join(work, "catchword")
    index = os.path.join(root, "index")
    os.makedirs(root, exist_ok=True)
    schema = os.path.join(root, "schema.toml")
    with open(schema, "w") as f:
        f.write(SCHEMA)
    t0 = time.perf_counter()
    run([binary, "--index", index, "--schema", schema, "ingest", corpus,
         "--out", os.path.join(index, "staging"), "--quiet"])
    run([binary, "--index", index, "--schema", schema, "index", "build",
         "--records", os.path.join(index, "staging", "records.jsonl"),
         "--out", os.path.join(index, "current")])
    build_s = time.perf_counter() - t0
    size = dir_size(os.path.join(index, "current"))
    return index, size, build_s


def query_catchword_bench(binary, index, queries_file, limit, warmup):
    p = subprocess.run(
        [binary, index, queries_file, str(limit), str(warmup)],
        capture_output=True, text=True, check=True,
    )
    rows = [json.loads(line) for line in p.stdout.splitlines() if line.strip()]
    out = {}
    for row in rows:
        out.setdefault(row["cat"], []).append(row["ms"])
    return {cat: latencies(values) for cat, values in out.items()}


def build_sqlite(corpus, work):
    db = os.path.join(work, "sqlite", "compare.db")
    os.makedirs(os.path.dirname(db), exist_ok=True)
    if os.path.exists(db):
        os.remove(db)
    con = sqlite3.connect(db)
    con.execute("PRAGMA journal_mode=OFF")
    con.execute("PRAGMA synchronous=OFF")
    con.execute("PRAGMA temp_store=MEMORY")
    con.execute("PRAGMA cache_size=-200000")
    con.execute("CREATE TABLE docs(id TEXT PRIMARY KEY, title TEXT)")
    con.execute(
        "CREATE VIRTUAL TABLE fts USING fts5(title, content='docs', content_rowid='rowid', "
        "tokenize='unicode61 remove_diacritics 2')"
    )
    t0 = time.perf_counter()
    batch = []
    with open(corpus) as f:
        for line in f:
            o = json.loads(line)
            batch.append((o["id"], o["title"]))
            if len(batch) >= 10000:
                con.executemany("INSERT INTO docs(id, title) VALUES (?, ?)", batch)
                batch.clear()
    if batch:
        con.executemany("INSERT INTO docs(id, title) VALUES (?, ?)", batch)
    con.execute("INSERT INTO fts(fts) VALUES('rebuild')")
    con.commit()
    build_s = time.perf_counter() - t0
    size = os.path.getsize(db)
    return con, size, build_s


def query_sqlite(con, queries, limit, warmup):
    def title(q):
        match = '"' + q.replace('"', '""') + '"'
        row = con.execute(
            "SELECT d.id, bm25(fts) AS score FROM fts JOIN docs d ON d.rowid = fts.rowid "
            "WHERE fts MATCH ? ORDER BY score LIMIT ?",
            (match, limit),
        ).fetchall()
        return row

    def exact(q):
        return con.execute("SELECT id FROM docs WHERE id = ? LIMIT ?", (q, limit)).fetchall()

    for q in queries[:warmup]:
        if q["cat"] == "exact_id":
            exact(q["q"])
        else:
            title(q["q"])
    out = {}
    for q in queries:
        t0 = time.perf_counter()
        if q["cat"] == "exact_id":
            exact(q["q"])
        else:
            title(q["q"])
        out.setdefault(q["cat"], []).append((time.perf_counter() - t0) * 1000)
    return {cat: latencies(values) for cat, values in out.items()}


def build_tantivy(binary_path, corpus, work):
    index = os.path.join(work, "tantivy", "index")
    os.makedirs(os.path.dirname(index), exist_ok=True)
    t0 = time.perf_counter()
    run([binary_path, "index", corpus, index])
    build_s = time.perf_counter() - t0
    return index, dir_size(index), build_s


def query_tantivy(binary_path, index, queries_file, limit, warmup):
    p = subprocess.run(
        [binary_path, "query", index, queries_file, str(limit), str(warmup)],
        capture_output=True, text=True, check=True,
    )
    rows = [json.loads(line) for line in p.stdout.splitlines() if line.strip()]
    out = {}
    for row in rows:
        out.setdefault(row["cat"], []).append(row["ms"])
    return {cat: latencies(values) for cat, values in out.items()}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--records", required=True)
    ap.add_argument("--work", default="benchmarks/compare")
    ap.add_argument("--binary", default="./target/release/catchword")
    ap.add_argument("--tantivy", default="tools/tantivy_bench/target/release/tantivy-bench")
    ap.add_argument("--limit", type=int, default=10)
    ap.add_argument("--warmup", type=int, default=5)
    ap.add_argument("--catchword-bench", default="./target/release/catchword_bench")
    args = ap.parse_args()

    root = os.path.abspath(args.work)
    os.makedirs(root, exist_ok=True)
    corpus = os.path.join(root, "corpus.jsonl")
    n = make_corpus(args.records, corpus)
    sample = load_sample(corpus)
    queries_file = os.path.join(root, "queries.jsonl")
    queries = make_queries(sample, queries_file, args.limit)

    cw_index, cw_size, cw_build = build_catchword(args.binary, corpus, root)
    cw_queries = query_catchword_bench(
        args.catchword_bench, os.path.join(cw_index, "current"),
        queries_file, args.limit, args.warmup
    )

    con, sql_size, sql_build = build_sqlite(corpus, root)
    sql_queries = query_sqlite(con, queries, args.limit, args.warmup)
    con.close()

    tan_index, tan_size, tan_build = build_tantivy(args.tantivy, corpus, root)
    tan_queries = query_tantivy(
        args.tantivy, tan_index, queries_file, args.limit, args.warmup
    )

    report = {
        "corpus": {"records": n, "bytes": os.path.getsize(corpus)},
        "limit": args.limit,
        "engines": {
            "catchword": {
                "build_s": round(cw_build, 2),
                "index_bytes": cw_size,
                "index_mb": round(cw_size / 1_000_000, 1),
                "queries": cw_queries,
            },
            "sqlite_fts5": {
                "build_s": round(sql_build, 2),
                "index_bytes": sql_size,
                "index_mb": round(sql_size / 1_000_000, 1),
                "queries": sql_queries,
            },
            "tantivy": {
                "build_s": round(tan_build, 2),
                "index_bytes": tan_size,
                "index_mb": round(tan_size / 1_000_000, 1),
                "queries": tan_queries,
            },
        },
    }
    out = os.path.join(root, "comparison.json")
    with open(out, "w") as f:
        json.dump(report, f, indent=2)

    print("| engine | build s | index MB | title p50 | title p95 | exact p50 | exact p95 |")
    print("|---|---:|---:|---:|---:|---:|---:|")
    for name, e in report["engines"].items():
        q = e["queries"]
        print(
            f"| {name} | {e['build_s']} | {e['index_mb']} | "
            f"{q.get('title', {}).get('p50_ms', '—')} | {q.get('title', {}).get('p95_ms', '—')} | "
            f"{q.get('exact_id', {}).get('p50_ms', '—')} | {q.get('exact_id', {}).get('p95_ms', '—')} |"
        )
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
