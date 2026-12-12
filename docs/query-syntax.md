# Query syntax

## Fields

```
id:doc-42
category:news
title:Hello
body:*brown fox*
url:https://example.com/page
```

- `exact` fields use the configured normalizer.
- `text` fields are tokenized.
- `trigram` fields accept substrings and wildcards.

## Wildcards

- `*` matches any sequence.
- `?` matches one character.
- A trigram query needs at least three non-wildcard characters.

## Bare terms

```bash
catchword search 'Hello'
```

Bare terms search the fields listed in `default_text_fields`. Text terms use
BM25 and OR semantics: documents matching more terms, or matching a rare term,
rank higher. Exact and trigram terms act as filters, so `category:news Hello`
ranks `Hello` matches inside `news` only.

## Output

```bash
catchword search 'title:Hello' --format table
catchword search 'title:Hello' --format json
catchword search 'title:Hello' --format csv
```

The JSON response contains the query, total count, returned count, elapsed
time, full records, a parallel `scores` array and a parallel `snippets` array.
Snippets are HTML-safe and mark matched words with `<mark>`. The record also
contains `_score`, and `_snippet` when a snippet was found. Use
`/search?...&records=false` to return IDs and scores without records or
snippets.
