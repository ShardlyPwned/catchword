use crate::normalize;

#[derive(Clone, Debug)]
struct WordSpan {
    start: usize,
    end: usize,
    normalized: String,
}

/// Build an HTML-safe snippet around the first matching term. Matched words are
/// wrapped in `<mark>`; surrounding text is escaped.
pub fn make_snippet(text: &str, terms: &[String], max_chars: usize) -> Option<String> {
    if terms.is_empty() || text.is_empty() {
        return None;
    }
    let spans = word_spans(text);
    let first = spans
        .iter()
        .find(|s| terms.iter().any(|t| t == &s.normalized))?;

    let before_chars = max_chars.max(40) / 3;
    let after_chars = max_chars.max(40) - before_chars;
    let start = text[..first.start]
        .char_indices()
        .rev()
        .nth(before_chars.saturating_sub(1))
        .map(|(i, _)| i)
        .unwrap_or(0);
    let end = text[first.end..]
        .char_indices()
        .nth(after_chars)
        .map(|(i, _)| first.end + i)
        .unwrap_or(text.len());

    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    let mut cursor = start;
    for span in &spans {
        if span.start < start || span.end > end {
            continue;
        }
        if !terms.iter().any(|t| t == &span.normalized) {
            continue;
        }
        out.push_str(&escape(&text[cursor..span.start]));
        out.push_str("<mark>");
        out.push_str(&escape(&text[span.start..span.end]));
        out.push_str("</mark>");
        cursor = span.end;
    }
    out.push_str(&escape(&text[cursor..end]));
    if end < text.len() {
        out.push('…');
    }
    Some(out)
}

fn word_spans(text: &str) -> Vec<WordSpan> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in text.char_indices() {
        if c.is_alphanumeric() {
            if start.is_none() {
                start = Some(i);
            }
        } else if let Some(s) = start.take() {
            out.push(WordSpan {
                start: s,
                end: i,
                normalized: normalize::ascii_fold(&text[s..i]),
            });
        }
    }
    if let Some(s) = start {
        out.push(WordSpan {
            start: s,
            end: text.len(),
            normalized: normalize::ascii_fold(&text[s..]),
        });
    }
    out
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlights_first_match() {
        let s = make_snippet("the quick brown fox", &["brown".into()], 80).unwrap();
        assert!(s.contains("<mark>brown</mark>"));
        assert!(s.contains("quick"));
    }

    #[test]
    fn escapes_html() {
        let s = make_snippet("a <b> tag", &["tag".into()], 80).unwrap();
        assert!(s.contains("&lt;b&gt;"));
        assert!(s.contains("<mark>tag</mark>"));
    }

    #[test]
    fn no_match_is_none() {
        assert!(make_snippet("hello", &["missing".into()], 80).is_none());
    }
}
