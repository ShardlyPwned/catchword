use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Schema {
    pub index: IndexConfig,
    #[serde(default)]
    pub fields: Vec<Field>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IndexConfig {
    pub name: String,
    #[serde(default)]
    pub default_text_fields: Vec<String>,
    #[serde(default)]
    pub display_fields: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Field {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: FieldType,
    #[serde(default)]
    pub normalizer: Normalizer,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum FieldType {
    Exact,
    Text,
    Trigram,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Normalizer {
    #[default]
    None,
    Trim,
    Lower,
    AsciiFold,
    CollapseWs,
    Digits,
    Date,
}

impl Normalizer {
    pub fn apply(self, value: &str) -> String {
        match self {
            Normalizer::None => value.to_string(),
            Normalizer::Trim => value.trim().to_string(),
            Normalizer::Lower => value.trim().to_lowercase(),
            Normalizer::AsciiFold => crate::normalize::ascii_fold(value),
            Normalizer::CollapseWs => value.split_whitespace().collect::<Vec<_>>().join(" "),
            Normalizer::Digits => value.chars().filter(|c| c.is_ascii_digit()).collect(),
            Normalizer::Date => {
                crate::normalize::normalize_date(value).unwrap_or_else(|| value.trim().to_string())
            }
        }
    }
}

impl Schema {
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("read schema {}", path.display()))?;
        let schema: Schema = toml::from_str(&text)?;
        schema.validate()?;
        Ok(schema)
    }

    pub fn validate(&self) -> Result<()> {
        anyhow::ensure!(!self.index.name.trim().is_empty(), "index.name is empty");
        let mut seen = std::collections::HashSet::new();
        for f in &self.fields {
            anyhow::ensure!(
                !f.name.trim().is_empty() && !f.name.contains(char::is_whitespace),
                "invalid field name: {:?}",
                f.name
            );
            anyhow::ensure!(seen.insert(f.name.clone()), "duplicate field: {}", f.name);
        }
        for name in &self.index.default_text_fields {
            let f = self
                .field(name)
                .with_context(|| format!("default_text_fields references unknown field {name}"))?;
            anyhow::ensure!(f.kind == FieldType::Text, "{name} is not a text field");
        }
        for name in &self.index.display_fields {
            self.field(name)
                .with_context(|| format!("display_fields references unknown field {name}"))?;
        }
        Ok(())
    }

    pub fn field(&self, name: &str) -> Option<&Field> {
        self.fields.iter().find(|f| f.name == name)
    }

    pub fn default_text_fields(&self) -> Vec<&Field> {
        self.index
            .default_text_fields
            .iter()
            .filter_map(|n| self.field(n))
            .collect()
    }

    pub fn display_fields(&self) -> Vec<&Field> {
        if !self.index.display_fields.is_empty() {
            return self
                .index
                .display_fields
                .iter()
                .filter_map(|n| self.field(n))
                .collect();
        }
        self.fields.iter().take(5).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn parse_schema() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("schema.toml");
        let mut f = std::fs::File::create(&p).unwrap();
        writeln!(
            f,
            r#"
[index]
name = "docs"
default_text_fields = ["title"]
display_fields = ["title", "url"]

[[fields]]
name = "id"
type = "exact"

[[fields]]
name = "title"
type = "text"
normalizer = "ascii_fold"

[[fields]]
name = "body"
type = "trigram"

[[fields]]
name = "url"
type = "exact"
normalizer = "lower"
"#
        )
        .unwrap();
        let s = Schema::load(&p).unwrap();
        assert_eq!(s.fields.len(), 4);
        assert_eq!(s.default_text_fields().len(), 1);
        assert_eq!(s.display_fields().len(), 2);
        assert_eq!(s.field("title").unwrap().normalizer, Normalizer::AsciiFold);
    }

    #[test]
    fn rejects_duplicate_fields() {
        let s = Schema {
            index: IndexConfig {
                name: "x".into(),
                default_text_fields: vec![],
                display_fields: vec![],
            },
            fields: vec![
                Field {
                    name: "a".into(),
                    kind: FieldType::Exact,
                    normalizer: Normalizer::None,
                },
                Field {
                    name: "a".into(),
                    kind: FieldType::Text,
                    normalizer: Normalizer::None,
                },
            ],
        };
        assert!(s.validate().is_err());
    }

    #[test]
    fn normalizers() {
        assert_eq!(Normalizer::AsciiFold.apply("Élodie"), "elodie");
        assert_eq!(Normalizer::Digits.apply("+33 (0)6 12"), "330612");
        assert_eq!(Normalizer::CollapseWs.apply("  a   b "), "a b");
        assert_eq!(Normalizer::None.apply(" a "), " a ");
        assert_eq!(Normalizer::Trim.apply(" a "), "a");
    }

    #[test]
    fn display_fallback() {
        let s = Schema {
            index: IndexConfig {
                name: "x".into(),
                default_text_fields: vec![],
                display_fields: vec![],
            },
            fields: vec![Field {
                name: "a".into(),
                kind: FieldType::Exact,
                normalizer: Normalizer::None,
            }],
        };
        assert_eq!(s.display_fields().len(), 1);
    }

    #[test]
    fn invalid_default_field() {
        let s = Schema {
            index: IndexConfig {
                name: "x".into(),
                default_text_fields: vec!["missing".into()],
                display_fields: vec![],
            },
            fields: vec![],
        };
        assert!(s.validate().is_err());
    }
}
