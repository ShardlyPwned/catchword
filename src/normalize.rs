use chrono::{Datelike, NaiveDate};

/// Trim and collapse whitespace. Returns None for empty values.
fn clean(s: &str) -> Option<String> {
    let mut out = String::with_capacity(s.len());
    let mut last_space = false;
    for c in s.chars() {
        if c == '\0' {
            continue;
        }
        if c.is_whitespace() {
            if !last_space && !out.is_empty() {
                out.push(' ');
            }
            last_space = true;
        } else {
            out.push(c);
            last_space = false;
        }
    }
    let out = out.trim().to_string();
    if out.is_empty() { None } else { Some(out) }
}

/// Casefold and strip diacritics.
pub fn ascii_fold(s: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    s.nfd()
        .filter(|c| !unicode_normalization::char::is_combining_mark(*c))
        .collect::<String>()
        .to_lowercase()
}

pub fn tokenize(s: &str) -> Vec<String> {
    ascii_fold(s)
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| t.to_string())
        .collect()
}

/// Parse common date formats to ISO 8601. Supports partial dates
/// `YYYY` and `YYYY-MM`; never invents a missing component.
pub fn normalize_date(s: &str) -> Option<String> {
    let s = clean(s)?;
    for fmt in ["%Y-%m-%d", "%d/%m/%Y", "%d-%m-%Y", "%Y/%m/%d"] {
        if let Ok(d) = NaiveDate::parse_from_str(&s, fmt) {
            if (1800..=2200).contains(&d.year()) {
                return Some(d.format("%Y-%m-%d").to_string());
            }
        }
    }
    if let Some((y, m)) = s.split_once('-') {
        if y.len() == 4 && m.len() == 2 {
            if let (Ok(y), Ok(m)) = (y.parse::<i32>(), m.parse::<u32>()) {
                if (1800..=2200).contains(&y) && (1..=12).contains(&m) {
                    return Some(format!("{y:04}-{m:02}"));
                }
            }
        }
    }
    if s.len() == 4 && s.chars().all(|c| c.is_ascii_digit()) {
        if let Ok(y) = s.parse::<i32>() {
            if (1800..=2200).contains(&y) {
                return Some(format!("{y:04}"));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fold() {
        assert_eq!(ascii_fold("Élodie"), "elodie");
        assert_eq!(tokenize("Jean-Luc  DUPONT"), vec!["jean", "luc", "dupont"]);
    }

    #[test]
    fn dates() {
        assert_eq!(normalize_date("1978-02-16"), Some("1978-02-16".into()));
        assert_eq!(normalize_date("16/02/1978"), Some("1978-02-16".into()));
        assert_eq!(normalize_date("2009-02"), Some("2009-02".into()));
        assert_eq!(normalize_date("2009"), Some("2009".into()));
        assert_eq!(normalize_date("nope"), None);
    }

    #[test]
    fn partial_dates_are_not_invented() {
        assert_eq!(normalize_date("2009-13"), None);
        assert_eq!(normalize_date("1800"), Some("1800".into()));
    }

    #[test]
    fn clean_value() {
        assert_eq!(clean("  a   b "), Some("a b".into()));
        assert_eq!(clean("   "), None);
    }

    #[test]
    fn tokens() {
        assert_eq!(tokenize("A a b"), vec!["a", "a", "b"]);
    }
}
