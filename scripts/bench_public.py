#!/usr/bin/env python3
"""Reproducible public benchmark for Catchword.

The corpus is a public Wikipedia dump. It is downloaded or streamed at runtime
and is not stored in the repository. The default is a 20k-page Simple English
Wikipedia run; use --max-pages 1000000 with --stream for a 1M-page run.
"""
import argparse
import bz2
import concurrent.futures
import json
import os
import platform
import random
import shutil
import statistics
import subprocess
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
import xml.etree.ElementTree as ET

SIMPLEWIKI = (
    "https://dumps.wikimedia.org/simplewiki/latest/"
    "simplewiki-latest-pages-articles.xml.bz2"
)
ENWIKI = (
    "https://dumps.wikimedia.org/enwiki/latest/"
    "enwiki-latest-pages-articles.xml.bz2"
)
USER_AGENT = "catchword-benchmark/0.1 (open-source benchmark)"


def dataset_name(url):
    if "simplewiki" in url:
        return "simplewiki", "https://simple.wikipedia.org"
    if "enwiki" in url:
        return "enwiki", "https://en.wikipedia.org"
    return "wikipedia", "https://wikipedia.org"


def download_file(url, path):
    if os.path.exists(path):
        return
    os.makedirs(os.path.dirname(path), exist_ok=True)
    delay = 5.0
    for attempt in range(1, 9):
        print(f"downloading {url} (attempt {attempt})", file=sys.stderr)
        req = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
        try:
            with urllib.request.urlopen(req, timeout=120) as r, open(
                path + ".tmp", "wb"
            ) as f:
                expected = r.headers.get("Content-Length")
                while True:
                    chunk = r.read(1 << 20)
                    if not chunk:
                        break
                    f.write(chunk)
            if expected and os.path.getsize(path + ".tmp") != int(expected):
                raise OSError(
                    f"short download: {os.path.getsize(path + '.tmp')} != {expected}"
                )
            os.replace(path + ".tmp", path)
            return
        except urllib.error.HTTPError as e:
            wait = delay
            if e.code == 429:
                retry_after = e.headers.get("Retry-After")
                if retry_after and retry_after.isdigit():
                    wait = max(wait, float(retry_after))
            print(f"HTTP {e.code}; retrying in {wait:.0f}s", file=sys.stderr)
            try:
                os.remove(path + ".tmp")
            except OSError:
                pass
            time.sleep(wait)
            delay = min(delay * 2, 120.0)
        except (urllib.error.URLError, OSError) as e:
            print(f"download error: {e}; retrying in {delay:.0f}s", file=sys.stderr)
            try:
                os.remove(path + ".tmp")
            except OSError:
                pass
            time.sleep(delay)
            delay = min(delay * 2, 120.0)
    raise RuntimeError(f"failed to download {url}")


def open_dump(url, path, stream):
    if stream:
        req = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
        response = urllib.request.urlopen(req, timeout=120)
        return bz2.BZ2File(response, "rb")
    download_file(url, path)
    return bz2.open(path, "rb")


def download_parts(urls, root):
    paths = [os.path.join(root, "dumps", os.path.basename(u)) for u in urls]
    with concurrent.futures.ThreadPoolExecutor(max_workers=min(2, len(urls))) as pool:
        list(pool.map(lambda pair: download_file(*pair), zip(urls, paths)))
    return paths


def convert_parts(paths, out, max_pages, base_url, max_body_chars):
    n = 0
    with open(out, "w", encoding="utf-8") as g:
        for path in paths:
            with bz2.open(path, "rb") as dump:
                for _event, elem in ET.iterparse(dump, events=("end",)):
                    if localname(elem.tag) != "page":
                        continue
                    title = ""
                    page_id = ""
                    body = ""
                    for child in elem:
                        name = localname(child.tag)
                        if name == "title":
                            title = child.text or ""
                        elif name == "id" and not page_id:
                            page_id = child.text or ""
                        elif name == "revision":
                            for rev in child:
                                if localname(rev.tag) == "text":
                                    body = rev.text or ""
                    if page_id and title:
                        if max_body_chars:
                            body = body[:max_body_chars]
                        rec = {
                            "id": page_id,
                            "title": title,
                            "title_ngram": title,
                            "body": body,
                            "url": f"{base_url}/?curid={page_id}",
                        }
                        g.write(json.dumps(rec, ensure_ascii=False) + "\n")
                        n += 1
                    elem.clear()
                    if max_pages and n >= max_pages:
                        print(f"converted {n} pages", file=sys.stderr)
                        return n
    print(f"converted {n} pages", file=sys.stderr)
    return n


def localname(tag):
    return tag.rsplit("}", 1)[-1]


def convert(dump, out, max_pages, base_url, max_body_chars):
    n = 0
    with dump, open(out, "w", encoding="utf-8") as g:
        for _event, elem in ET.iterparse(dump, events=("end",)):
            if localname(elem.tag) != "page":
                continue
            title = ""
            page_id = ""
            body = ""
            for child in elem:
                name = localname(child.tag)
                if name == "title":
                    title = child.text or ""
                elif name == "id" and not page_id:
                    page_id = child.text or ""
                elif name == "revision":
                    for rev in child:
                        if localname(rev.tag) == "text":
                            body = rev.text or ""
            if page_id and title:
                if max_body_chars:
                    body = body[:max_body_chars]
                rec = {
                    "id": page_id,
                    "title": title,
                    "title_ngram": title,
                    "body": body,
                    "url": f"{base_url}/?curid={page_id}",
                }
                g.write(json.dumps(rec, ensure_ascii=False) + "\n")
                n += 1
            elem.clear()
            if max_pages and n >= max_pages:
                break
    print(f"converted {n} pages", file=sys.stderr)
    return n


def schema_text():
    return """[index]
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
"""


def run(cmd):
    print("+", " ".join(cmd), file=sys.stderr)
    subprocess.run(cmd, check=True)


def time_binary():
    for name in ("/usr/bin/time", "/bin/time"):
        if os.path.exists(name):
            return name
    return None


def parse_maxrss(stderr):
    for line in stderr.splitlines():
        if "Maximum resident set size" in line:
            try:
                return int(line.split(":", 1)[1].strip()) / 1024.0
            except ValueError:
                return None
    return None


def run_measured(cmd):
    print("+", " ".join(cmd), file=sys.stderr)
    timer = time_binary()
    t0 = time.perf_counter()
    if timer:
        p = subprocess.run([timer, "-v", *cmd], capture_output=True, text=True)
        elapsed = time.perf_counter() - t0
        if p.returncode != 0:
            print(p.stdout, file=sys.stderr)
            print(p.stderr, file=sys.stderr)
            raise SystemExit(f"command failed: {' '.join(cmd)}")
        return elapsed, parse_maxrss(p.stderr)
    p = subprocess.run(cmd, capture_output=True, text=True)
    elapsed = time.perf_counter() - t0
    if p.returncode != 0:
        print(p.stdout, file=sys.stderr)
        print(p.stderr, file=sys.stderr)
        raise SystemExit(f"command failed: {' '.join(cmd)}")
    return elapsed, None


def pct(values, p):
    values = sorted(values)
    return values[min(len(values) - 1, int(round((len(values) - 1) * p)))]


def cpu_model():
    try:
        with open("/proc/cpuinfo") as f:
            for line in f:
                if line.startswith("model name"):
                    return line.split(":", 1)[1].strip()
    except OSError:
        pass
    return platform.processor() or "unknown"


def mem_total_mb():
    try:
        with open("/proc/meminfo") as f:
            for line in f:
                if line.startswith("MemTotal:"):
                    return int(line.split()[1]) / 1024.0
    except OSError:
        pass
    return None


def proc_rss_mb(pid):
    out = {}
    try:
        with open(f"/proc/{pid}/status") as f:
            for line in f:
                if line.startswith(("VmRSS:", "VmHWM:")):
                    key, value = line.split(":", 1)
                    out[key] = int(value.split()[0]) / 1024.0
    except OSError:
        pass
    return out


def dir_size(path):
    total = 0
    for dirpath, _dirnames, filenames in os.walk(path):
        for name in filenames:
            total += os.path.getsize(os.path.join(dirpath, name))
    return total


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--max-pages", type=int, default=20000)
    ap.add_argument("--work", default="benchmarks/public")
    ap.add_argument("--port", type=int, default=1337)
    ap.add_argument("--binary", default="./target/release/catchword")
    ap.add_argument("--dump-url", default=SIMPLEWIKI)
    ap.add_argument(
        "--dump-parts",
        nargs="+",
        help="one or more complete bz2 dump parts to download and process in order",
    )
    ap.add_argument("--stream", action="store_true", help="stream the dump instead of saving it")
    ap.add_argument("--max-body-chars", type=int, default=0)
    ap.add_argument("--limit", type=int, default=10)
    ap.add_argument("--warmup", type=int, default=5)
    ap.add_argument(
        "--reuse",
        action="store_true",
        help="reuse records.jsonl and index/current; only rerun the query workload",
    )
    args = ap.parse_args()

    if args.dump_parts and args.stream:
        raise SystemExit("--dump-parts and --stream are mutually exclusive")
    first_url = args.dump_parts[0] if args.dump_parts else args.dump_url
    dataset, base_url = dataset_name(first_url)
    root = os.path.abspath(args.work)
    os.makedirs(root, exist_ok=True)
    dump = os.path.join(root, f"{dataset}.xml.bz2")
    records = os.path.join(root, "records.jsonl")
    schema = os.path.join(root, "schema.toml")
    index = os.path.join(root, "index")

    report_path = os.path.join(root, "report.json")
    prior = json.load(open(report_path)) if os.path.exists(report_path) else {}
    disk_before = shutil.disk_usage(root)
    if args.reuse:
        if not os.path.exists(records) or not os.path.exists(
            os.path.join(index, "current", "manifest.json")
        ):
            raise SystemExit("--reuse requires records.jsonl and index/current")
        indexed_pages = sum(1 for _ in open(records))
        convert_s = prior.get("convert_s", 0.0)
        ingest_s = prior.get("ingest_s", 0.0)
        ingest_rss = prior.get("ingest_peak_rss_mb")
        build_s = prior.get("build_s", 0.0)
        build_rss = prior.get("build_peak_rss_mb")
    else:
        t0 = time.time()
        if args.dump_parts:
            parts = download_parts(args.dump_parts, root)
            indexed_pages = convert_parts(
                parts, records, args.max_pages, base_url, args.max_body_chars
            )
        else:
            stream = open_dump(args.dump_url, dump, args.stream)
            indexed_pages = convert(
                stream, records, args.max_pages, base_url, args.max_body_chars
            )
        convert_s = time.time() - t0

        with open(schema, "w") as f:
            f.write(schema_text())

        ingest_s, ingest_rss = run_measured(
            [args.binary, "--index", index, "--schema", schema, "ingest",
             records, "--out", os.path.join(index, "staging"), "--quiet"]
        )
        build_s, build_rss = run_measured(
            [args.binary, "--index", index, "--schema", schema, "index", "build",
             "--records", os.path.join(index, "staging", "records.jsonl"),
             "--out", os.path.join(index, "current")]
        )

    docs = []
    with open(records) as f:
        for line in f:
            if len(docs) >= 300:
                break
            docs.append(json.loads(line))

    srv = subprocess.Popen(
        [args.binary, "--index", os.path.join(index, "current"),
         "serve", "--bind", f"127.0.0.1:{args.port}"],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    )
    base = f"http://127.0.0.1:{args.port}"
    for _ in range(100):
        try:
            urllib.request.urlopen(base + "/health", timeout=1)
            break
        except Exception:
            time.sleep(0.1)

    queries = []
    for d in docs[:50]:
        queries.append(("exact_id", f"id:{d['id']}"))
        queries.append(("exact_url", f"url:{d['url']}"))
        first = d["title"].split()[0] if d["title"].split() else d["title"]
        queries.append(("title", f"title:{first}"))
        title = d["title"].strip()
        if len(title) >= 8:
            sub = title[:8]
            queries.append(("substring", f"title_ngram:*{sub}*"))
            queries.append(("prefix", f"title_ngram:{sub}*"))
    rng = random.Random(7)
    rng.shuffle(queries)

    def fetch(cat, q):
        url = base + "/search?" + urllib.parse.urlencode({"q": q, "limit": args.limit})
        t = time.perf_counter()
        with urllib.request.urlopen(url, timeout=60) as r:
            json.load(r)
        return (time.perf_counter() - t) * 1000

    for cat, q in queries[: args.warmup]:
        try:
            fetch(cat, q)
        except Exception as e:
            print("warmup failed", cat, e, file=sys.stderr)

    lat = {}
    for cat, q in queries:
        try:
            value = fetch(cat, q)
            lat.setdefault(cat, []).append(value)
        except Exception as e:
            print("query failed", cat, e, file=sys.stderr)
    server_mem = proc_rss_mb(srv.pid)
    srv.terminate()
    srv.wait(timeout=10)

    index_bytes = dir_size(os.path.join(index, "current"))
    disk_after = shutil.disk_usage(root)
    report = {
        "dataset": dataset,
        "dump": args.dump_parts if args.dump_parts else args.dump_url,
        "streamed": args.stream,
        "max_pages": args.max_pages,
        "reused_index": args.reuse,
        "pages_indexed": indexed_pages,
        "pages_sampled": len(docs),
        "limit": args.limit,
        "convert_s": round(convert_s, 2),
        "ingest_s": round(ingest_s, 2),
        "ingest_peak_rss_mb": round(ingest_rss, 1) if ingest_rss else None,
        "build_s": round(build_s, 2),
        "build_peak_rss_mb": round(build_rss, 1) if build_rss else None,
        "index_bytes": index_bytes,
        "index_mb": round(index_bytes / 1_000_000, 1),
        "records_bytes": os.path.getsize(records),
        "records_mb": round(os.path.getsize(records) / 1_000_000, 1),
        "server_rss_mb": round(server_mem.get("VmRSS", 0), 1),
        "server_peak_rss_mb": round(server_mem.get("VmHWM", 0), 1),
        "hardware": {
            "cpu": cpu_model(),
            "cores": os.cpu_count(),
            "ram_total_mb": round(mem_total_mb() or 0, 1),
            "platform": platform.platform(),
        },
        "disk": {
            "work_free_gb_before": round(disk_before.free / (1 << 30), 1),
            "work_free_gb_after": round(disk_after.free / (1 << 30), 1),
        },
        "load_avg": [round(v, 2) for v in os.getloadavg()],
        "queries": {},
    }
    for cat, values in sorted(lat.items()):
        report["queries"][cat] = {
            "n": len(values),
            "p50_ms": round(pct(values, 0.5), 3),
            "p95_ms": round(pct(values, 0.95), 3),
            "p99_ms": round(pct(values, 0.99), 3),
            "mean_ms": round(statistics.fmean(values), 3),
        }
    out = os.path.join(root, "report.json")
    with open(out, "w") as f:
        json.dump(report, f, indent=2)
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
