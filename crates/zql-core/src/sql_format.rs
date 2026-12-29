use serde::{Deserialize, Serialize};

/// Overall SQL clause alignment and line-breaking style.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum SqlFormatStyle {
    /// DataGrip / standard hierarchical indentation: major clauses left-aligned,
    /// SELECT lists, JOIN/ON, WHERE conditions and subqueries indented hierarchically.
    #[default]
    Standard,
    /// PL/SQL Developer / river style: major keywords right-aligned to a shared vertical river
    /// (e.g. `SELECT`, `  FROM`, ` INNER JOIN`, `    ON`, ` WHERE`, `   AND`).
    River,
    /// Compact style: separates major clauses while keeping column lists and short conditions inline.
    Compact,
}

impl SqlFormatStyle {
    pub const ALL: [Self; 3] = [Self::Standard, Self::River, Self::Compact];
}

/// Indentation unit used by SQL formatting.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum SqlIndentStyle {
    Spaces2,
    #[default]
    Spaces4,
    Tab,
}

impl SqlIndentStyle {
    pub const ALL: [Self; 3] = [Self::Spaces4, Self::Spaces2, Self::Tab];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Spaces2 => "  ",
            Self::Spaces4 => "    ",
            Self::Tab => "\t",
        }
    }

    /// Visual column width used for alignment calculations.
    pub const fn width(self) -> usize {
        match self {
            Self::Spaces2 => 2,
            Self::Spaces4 => 4,
            Self::Tab => 4,
        }
    }
}

/// Casing policy for SQL keywords during formatting.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum SqlKeywordCase {
    #[default]
    Upper,
    Lower,
    Preserve,
}

impl SqlKeywordCase {
    pub const ALL: [Self; 3] = [Self::Upper, Self::Lower, Self::Preserve];
}

/// Comma placement when breaking multi-item lists (`SELECT`, `GROUP BY`, `ORDER BY`, `SET`, DDL columns).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum SqlCommaPosition {
    #[default]
    Trailing,
    Leading,
}

impl SqlCommaPosition {
    pub const ALL: [Self; 2] = [Self::Trailing, Self::Leading];
}

const fn default_true() -> bool {
    true
}

/// User-configurable SQL beautifier options shared across `zql-core`, `zql-dialects`,
/// `zql-store`, `zql-server`, and desktop UI crates.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SqlFormatOptions {
    #[serde(default)]
    pub style: SqlFormatStyle,
    #[serde(default)]
    pub indent: SqlIndentStyle,
    #[serde(default)]
    pub keyword_case: SqlKeywordCase,
    #[serde(default)]
    pub comma_position: SqlCommaPosition,
    /// Indent `JOIN` clauses one level beneath `FROM` in `Standard` style (DataGrip convention).
    #[serde(default = "default_true")]
    pub indent_joins: bool,
    /// Break multi-item lists (`SELECT`, `GROUP BY`, `ORDER BY`, `SET`) onto separate lines.
    #[serde(default = "default_true")]
    pub break_select_columns: bool,
}

impl Default for SqlFormatOptions {
    fn default() -> Self {
        Self {
            style: SqlFormatStyle::Standard,
            indent: SqlIndentStyle::Spaces4,
            keyword_case: SqlKeywordCase::Upper,
            comma_position: SqlCommaPosition::Trailing,
            indent_joins: true,
            break_select_columns: true,
        }
    }
}

impl SqlFormatOptions {
    pub const fn datagrip() -> Self {
        Self {
            style: SqlFormatStyle::Standard,
            indent: SqlIndentStyle::Spaces4,
            keyword_case: SqlKeywordCase::Upper,
            comma_position: SqlCommaPosition::Trailing,
            indent_joins: true,
            break_select_columns: true,
        }
    }

    pub const fn plsql_river() -> Self {
        Self {
            style: SqlFormatStyle::River,
            indent: SqlIndentStyle::Spaces4,
            keyword_case: SqlKeywordCase::Upper,
            comma_position: SqlCommaPosition::Trailing,
            indent_joins: true,
            break_select_columns: true,
        }
    }

    pub const fn compact() -> Self {
        Self {
            style: SqlFormatStyle::Compact,
            indent: SqlIndentStyle::Spaces2,
            keyword_case: SqlKeywordCase::Upper,
            comma_position: SqlCommaPosition::Trailing,
            indent_joins: true,
            break_select_columns: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sql_format_options_json_roundtrip_and_missing_fields_default() {
        let empty: SqlFormatOptions = serde_json::from_str("{}").expect("empty object defaults");
        assert_eq!(empty, SqlFormatOptions::default());

        let custom = SqlFormatOptions {
            style: SqlFormatStyle::River,
            indent: SqlIndentStyle::Spaces2,
            keyword_case: SqlKeywordCase::Lower,
            comma_position: SqlCommaPosition::Leading,
            indent_joins: false,
            break_select_columns: false,
        };
        let encoded = serde_json::to_string(&custom).expect("serialize");
        let decoded: SqlFormatOptions = serde_json::from_str(&encoded).expect("deserialize");
        assert_eq!(decoded, custom);
    }
}
