use catchword::engine::build::{BuildOptions, build};
use catchword::engine::multi::MultiEngine;
use catchword::engine::search::SearchOptions;
use catchword::schema::{Field, FieldType, IndexConfig, Normalizer, Schema};
use serde_json::json;
use std::io::Write;

fn schema() -> Schema {
    Schema {
        index: IndexConfig {
            name: "docs".into(),
            default_text_fields: vec!["title".into()],
            display_fields: vec!["title".into(), "body".into()],
        },
        fields: vec![
            Field {
                name: "id".into(),
                kind: FieldType::Exact,
                normalizer: Normalizer::Lower,
            },
            Field {
                name: "title".into(),
                kind: FieldType::Text,
                normalizer: Normalizer::AsciiFold,
            },
            Field {
                name: "body".into(),
                kind: FieldType::Trigram,
                normalizer: Normalizer::AsciiFold,
            },
            Field {
                name: "category".into(),
                kind: FieldType::Exact,
                normalizer: Normalizer::Lower,
            },
        ],
    }
}

#[test]
fn exact_text_trigram_and_multi_segment() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    std::fs::create_dir_all(&root).unwrap();
    for (name, docs) in [
        (
            "a.jsonl",
            vec![
                ("id-1", "Hello World", "the quick brown fox", "news"),
                ("id-2", "Rust Search", "a fast local index", "tech"),
            ],
        ),
        (
            "b.jsonl",
            vec![("id-3", "Hello Again", "brown fox jumps", "news")],
        ),
    ] {
        let records = dir.path().join(name);
        let mut f = std::fs::File::create(&records).unwrap();
        for (id, title, body, category) in docs {
            let rec = json!({
                "doc_id": 0,
                "source_file": name,
                "source_record": 0,
                "fields": {"id": id, "title": title, "body": body, "category": category}
            });
            writeln!(f, "{}", rec).unwrap();
        }
        // Reassign sequential doc_ids per segment.
        let text = std::fs::read_to_string(&records).unwrap();
        let mut f = std::fs::File::create(&records).unwrap();
        for (i, line) in text.lines().enumerate() {
            let mut v: serde_json::Value = serde_json::from_str(line).unwrap();
            v["doc_id"] = json!(i);
            writeln!(f, "{}", v).unwrap();
        }
        let seg = root.join("segments").join(name.trim_end_matches(".jsonl"));
        build(&BuildOptions {
            records,
            out_dir: seg.clone(),
            schema: schema(),
        })
        .unwrap();
        MultiEngine::add_segment(&root, &seg).unwrap();
    }
    let engine = MultiEngine::open(&root).unwrap();
    assert_eq!(engine.total_docs(), 3);
    let ids = |q: &str| {
        engine
            .search(
                q,
                &SearchOptions {
                    limit: 100,
                    with_records: false,
                },
            )
            .unwrap()
            .doc_ids
    };
    assert_eq!(ids("id:id-1"), vec![0]);
    assert_eq!(ids("category:news"), vec![0, 2]);
    assert_eq!(ids("title:Hello"), vec![0, 2]);
    assert_eq!(ids("body:*brown fox*"), vec![0, 2]);
    assert_eq!(ids("Hello"), vec![0, 2]);
    assert_eq!(engine.record(2).unwrap()["fields"]["id"], "id-3");
}

#[test]
fn bm25_ranking_snippets_and_verified_substrings() {
    let dir = tempfile::tempdir().unwrap();
    let records = dir.path().join("docs.jsonl");
    let mut f = std::fs::File::create(&records).unwrap();
    for (i, (id, title, body, category)) in [
        ("a", "rust search engine", "abc-bcd", "tech"),
        ("b", "rust rust rust", "xxabcdxx", "tech"),
        ("c", "python only", "zzzz", "news"),
    ]
    .iter()
    .enumerate()
    {
        let rec = json!({
            "doc_id": i,
            "source_file": "docs.jsonl",
            "source_record": i,
            "fields": {"id": id, "title": title, "body": body, "category": category}
        });
        writeln!(f, "{}", rec).unwrap();
    }
    let seg = dir.path().join("segment");
    build(&BuildOptions {
        records,
        out_dir: seg.clone(),
        schema: schema(),
    })
    .unwrap();
    let engine = catchword::engine::search::Engine::open(&seg).unwrap();

    let ranked = engine
        .search(
            "title:rust",
            &SearchOptions {
                limit: 10,
                with_records: true,
            },
        )
        .unwrap();
    assert_eq!(ranked.doc_ids, vec![1, 0]);
    assert!(ranked.scores[0] > ranked.scores[1]);
    assert!(ranked.snippets[0].contains("<mark>rust</mark>"));
    assert_eq!(ranked.records[0]["fields"]["id"], "b");

    let filtered = engine
        .search(
            "category:tech rust",
            &SearchOptions {
                limit: 10,
                with_records: false,
            },
        )
        .unwrap();
    assert_eq!(filtered.doc_ids, vec![1, 0]);

    // "abc-bcd" has the query trigrams but not the contiguous substring.
    let verified = engine
        .search(
            "body:*abcd*",
            &SearchOptions {
                limit: 10,
                with_records: true,
            },
        )
        .unwrap();
    assert_eq!(verified.doc_ids, vec![1]);
    assert_eq!(verified.records[0]["fields"]["id"], "b");

    // A text term that matches nothing must not fall back to the exact filter.
    let none = engine
        .search(
            "category:tech title:nonexistent",
            &SearchOptions {
                limit: 10,
                with_records: false,
            },
        )
        .unwrap();
    assert!(none.doc_ids.is_empty());
}
