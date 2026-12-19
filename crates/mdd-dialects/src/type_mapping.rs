use mdd_core::DbType;
use serde::{Deserialize, Serialize};

/// Canonical database-agnostic type family for heterogeneous migration across all 11 dialects.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CanonicalTypeKind {
    Boolean,
    TinyInt,
    SmallInt,
    Int,
    BigInt,
    Float,
    Double,
    Decimal,
    Char,
    Varchar,
    Text,
    Clob,
    Binary,
    Varbinary,
    Blob,
    Date,
    Time,
    DateTime,
    TimestampTz,
    Json,
    Uuid,
    Xml,
    Unknown,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CanonicalType {
    pub kind: CanonicalTypeKind,
    pub length: Option<u32>,
    pub precision: Option<u32>,
    pub scale: Option<u32>,
    pub raw_type: String,
}

/// Normalize a source database column type string into a `CanonicalType`.
pub fn normalize_type(raw: &str) -> CanonicalType {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    let (base, params) = match lower.split_once('(') {
        Some((b, rest)) => (
            b.trim(),
            rest.split(')').next().unwrap_or("").trim(),
        ),
        None => (lower.as_str(), ""),
    };
    let nums: Vec<u32> = params
        .split(',')
        .filter_map(|p| p.split_whitespace().next()?.parse::<u32>().ok())
        .collect();

    let (kind, length, precision, scale) = match base {
        "bool" | "boolean" | "bit" => (CanonicalTypeKind::Boolean, None, None, None),
        "tinyint" | "int1" => {
            if nums.first() == Some(&1) {
                (CanonicalTypeKind::Boolean, None, None, None)
            } else {
                (CanonicalTypeKind::TinyInt, None, None, None)
            }
        }
        "smallint" | "int2" | "smallserial" => (CanonicalTypeKind::SmallInt, None, None, None),
        "int" | "integer" | "mediumint" | "int4" | "serial" | "int32" => {
            (CanonicalTypeKind::Int, None, None, None)
        }
        "bigint" | "int8" | "bigserial" | "int64" => (CanonicalTypeKind::BigInt, None, None, None),
        "float" | "real" | "float4" | "binary_float" | "float32" => {
            (CanonicalTypeKind::Float, None, None, None)
        }
        "double" | "double precision" | "float8" | "binary_double" | "float64" => {
            (CanonicalTypeKind::Double, None, None, None)
        }
        "decimal" | "numeric" | "number" | "dec" | "money" | "smallmoney" => (
            CanonicalTypeKind::Decimal,
            None,
            nums.first().copied(),
            nums.get(1).copied(),
        ),
        "char" | "nchar" | "character" | "bpchar" => {
            (CanonicalTypeKind::Char, nums.first().copied(), None, None)
        }
        "varchar" | "varchar2" | "nvarchar" | "nvarchar2" | "character varying" | "string" => {
            (CanonicalTypeKind::Varchar, nums.first().copied(), None, None)
        }
        "text" | "tinytext" | "mediumtext" | "longtext" | "ntext" => {
            (CanonicalTypeKind::Text, None, None, None)
        }
        "clob" | "nclob" | "long" => (CanonicalTypeKind::Clob, None, None, None),
        "binary" => (CanonicalTypeKind::Binary, nums.first().copied(), None, None),
        "varbinary" | "raw" | "bytea" => {
            (CanonicalTypeKind::Varbinary, nums.first().copied(), None, None)
        }
        "blob" | "tinyblob" | "mediumblob" | "longblob" | "image" => {
            (CanonicalTypeKind::Blob, None, None, None)
        }
        "date" => (CanonicalTypeKind::Date, None, None, None),
        "time" | "time without time zone" => (CanonicalTypeKind::Time, None, None, None),
        "datetime" | "datetime2" | "smalldatetime" | "timestamp" | "timestamp without time zone" => {
            (CanonicalTypeKind::DateTime, None, None, None)
        }
        "timestamptz" | "timestamp with time zone" | "datetimeoffset" | "timestamp with local time zone" => {
            (CanonicalTypeKind::TimestampTz, None, None, None)
        }
        "json" | "jsonb" => (CanonicalTypeKind::Json, None, None, None),
        "uuid" | "uniqueidentifier" => (CanonicalTypeKind::Uuid, None, None, None),
        "xml" | "xmltype" => (CanonicalTypeKind::Xml, None, None, None),
        _ => (CanonicalTypeKind::Unknown, nums.first().copied(), None, None),
    };

    CanonicalType {
        kind,
        length,
        precision,
        scale,
        raw_type: trimmed.to_string(),
    }
}

/// Emit target DDL column type for any of the 11 supported target dialects.
pub fn map_type_to_dialect(canonical: &CanonicalType, target: DbType) -> String {
    let p = canonical.precision.unwrap_or(18);
    let s = canonical.scale.unwrap_or(4);
    let len = canonical.length.unwrap_or(255);

    match target {
        DbType::PostgreSql => match canonical.kind {
            CanonicalTypeKind::Boolean => "BOOLEAN".into(),
            CanonicalTypeKind::TinyInt | CanonicalTypeKind::SmallInt => "SMALLINT".into(),
            CanonicalTypeKind::Int => "INTEGER".into(),
            CanonicalTypeKind::BigInt => "BIGINT".into(),
            CanonicalTypeKind::Float => "REAL".into(),
            CanonicalTypeKind::Double => "DOUBLE PRECISION".into(),
            CanonicalTypeKind::Decimal => format!("NUMERIC({p},{s})"),
            CanonicalTypeKind::Char => format!("CHAR({len})"),
            CanonicalTypeKind::Varchar => format!("VARCHAR({len})"),
            CanonicalTypeKind::Text | CanonicalTypeKind::Clob => "TEXT".into(),
            CanonicalTypeKind::Binary | CanonicalTypeKind::Varbinary | CanonicalTypeKind::Blob => {
                "BYTEA".into()
            }
            CanonicalTypeKind::Date => "DATE".into(),
            CanonicalTypeKind::Time => "TIME".into(),
            CanonicalTypeKind::DateTime => "TIMESTAMP".into(),
            CanonicalTypeKind::TimestampTz => "TIMESTAMPTZ".into(),
            CanonicalTypeKind::Json => "JSONB".into(),
            CanonicalTypeKind::Uuid => "UUID".into(),
            CanonicalTypeKind::Xml => "XML".into(),
            CanonicalTypeKind::Unknown => "TEXT".into(),
        },
        DbType::MySql | DbType::MariaDb | DbType::OceanBaseMySql => match canonical.kind {
            CanonicalTypeKind::Boolean => "TINYINT(1)".into(),
            CanonicalTypeKind::TinyInt => "TINYINT".into(),
            CanonicalTypeKind::SmallInt => "SMALLINT".into(),
            CanonicalTypeKind::Int => "INT".into(),
            CanonicalTypeKind::BigInt => "BIGINT".into(),
            CanonicalTypeKind::Float => "FLOAT".into(),
            CanonicalTypeKind::Double => "DOUBLE".into(),
            CanonicalTypeKind::Decimal => format!("DECIMAL({p},{s})"),
            CanonicalTypeKind::Char => format!("CHAR({})", len.min(255)),
            CanonicalTypeKind::Varchar => {
                if len > 16383 { "LONGTEXT".into() } else { format!("VARCHAR({len})") }
            }
            CanonicalTypeKind::Text | CanonicalTypeKind::Clob | CanonicalTypeKind::Xml => {
                "LONGTEXT".into()
            }
            CanonicalTypeKind::Binary => format!("BINARY({})", len.min(255)),
            CanonicalTypeKind::Varbinary => format!("VARBINARY({})", len.min(16383)),
            CanonicalTypeKind::Blob => "LONGBLOB".into(),
            CanonicalTypeKind::Date => "DATE".into(),
            CanonicalTypeKind::Time => "TIME".into(),
            CanonicalTypeKind::DateTime | CanonicalTypeKind::TimestampTz => "DATETIME(6)".into(),
            CanonicalTypeKind::Json => "JSON".into(),
            CanonicalTypeKind::Uuid => "CHAR(36)".into(),
            CanonicalTypeKind::Unknown => "TEXT".into(),
        },
        DbType::Oracle | DbType::OceanBaseOracle | DbType::Dameng => match canonical.kind {
            CanonicalTypeKind::Boolean => "NUMBER(1)".into(),
            CanonicalTypeKind::TinyInt => "NUMBER(3)".into(),
            CanonicalTypeKind::SmallInt => "NUMBER(5)".into(),
            CanonicalTypeKind::Int => "NUMBER(10)".into(),
            CanonicalTypeKind::BigInt => "NUMBER(19)".into(),
            CanonicalTypeKind::Float => "BINARY_FLOAT".into(),
            CanonicalTypeKind::Double => "BINARY_DOUBLE".into(),
            CanonicalTypeKind::Decimal => format!("NUMBER({},{s})", p.min(38)),
            CanonicalTypeKind::Char => format!("CHAR({})", len.min(2000)),
            CanonicalTypeKind::Varchar => {
                if len > 4000 { "CLOB".into() } else { format!("VARCHAR2({len})") }
            }
            CanonicalTypeKind::Text
            | CanonicalTypeKind::Clob
            | CanonicalTypeKind::Json
            | CanonicalTypeKind::Xml => "CLOB".into(),
            CanonicalTypeKind::Binary | CanonicalTypeKind::Varbinary => {
                if len > 2000 { "BLOB".into() } else { format!("RAW({len})") }
            }
            CanonicalTypeKind::Blob => "BLOB".into(),
            CanonicalTypeKind::Date => "DATE".into(),
            CanonicalTypeKind::Time => "VARCHAR2(16)".into(),
            CanonicalTypeKind::DateTime => "TIMESTAMP(6)".into(),
            CanonicalTypeKind::TimestampTz => "TIMESTAMP(6) WITH TIME ZONE".into(),
            CanonicalTypeKind::Uuid => "VARCHAR2(36)".into(),
            CanonicalTypeKind::Unknown => "CLOB".into(),
        },
        DbType::SqlServer => match canonical.kind {
            CanonicalTypeKind::Boolean => "BIT".into(),
            CanonicalTypeKind::TinyInt => "TINYINT".into(),
            CanonicalTypeKind::SmallInt => "SMALLINT".into(),
            CanonicalTypeKind::Int => "INT".into(),
            CanonicalTypeKind::BigInt => "BIGINT".into(),
            CanonicalTypeKind::Float => "REAL".into(),
            CanonicalTypeKind::Double => "FLOAT".into(),
            CanonicalTypeKind::Decimal => format!("DECIMAL({},{s})", p.min(38)),
            CanonicalTypeKind::Char => format!("NCHAR({})", len.min(4000)),
            CanonicalTypeKind::Varchar => {
                if len > 4000 { "NVARCHAR(MAX)".into() } else { format!("NVARCHAR({len})") }
            }
            CanonicalTypeKind::Text | CanonicalTypeKind::Clob | CanonicalTypeKind::Json => {
                "NVARCHAR(MAX)".into()
            }
            CanonicalTypeKind::Binary => format!("BINARY({})", len.min(8000)),
            CanonicalTypeKind::Varbinary | CanonicalTypeKind::Blob => "VARBINARY(MAX)".into(),
            CanonicalTypeKind::Date => "DATE".into(),
            CanonicalTypeKind::Time => "TIME".into(),
            CanonicalTypeKind::DateTime => "DATETIME2".into(),
            CanonicalTypeKind::TimestampTz => "DATETIMEOFFSET".into(),
            CanonicalTypeKind::Uuid => "UNIQUEIDENTIFIER".into(),
            CanonicalTypeKind::Xml => "XML".into(),
            CanonicalTypeKind::Unknown => "NVARCHAR(MAX)".into(),
        },
        DbType::Sqlite => match canonical.kind {
            CanonicalTypeKind::Boolean
            | CanonicalTypeKind::TinyInt
            | CanonicalTypeKind::SmallInt
            | CanonicalTypeKind::Int
            | CanonicalTypeKind::BigInt => "INTEGER".into(),
            CanonicalTypeKind::Float | CanonicalTypeKind::Double | CanonicalTypeKind::Decimal => {
                "REAL".into()
            }
            CanonicalTypeKind::Binary | CanonicalTypeKind::Varbinary | CanonicalTypeKind::Blob => {
                "BLOB".into()
            }
            _ => "TEXT".into(),
        },
        DbType::ClickHouse => match canonical.kind {
            CanonicalTypeKind::Boolean => "Bool".into(),
            CanonicalTypeKind::TinyInt => "Int8".into(),
            CanonicalTypeKind::SmallInt => "Int16".into(),
            CanonicalTypeKind::Int => "Int32".into(),
            CanonicalTypeKind::BigInt => "Int64".into(),
            CanonicalTypeKind::Float => "Float32".into(),
            CanonicalTypeKind::Double => "Float64".into(),
            CanonicalTypeKind::Decimal => format!("Decimal({},{s})", p.min(38)),
            CanonicalTypeKind::Date => "Date32".into(),
            CanonicalTypeKind::DateTime | CanonicalTypeKind::TimestampTz => "DateTime64(6)".into(),
            CanonicalTypeKind::Uuid => "UUID".into(),
            _ => "String".into(),
        },
        DbType::H2 => match canonical.kind {
            CanonicalTypeKind::Boolean => "BOOLEAN".into(),
            CanonicalTypeKind::TinyInt => "TINYINT".into(),
            CanonicalTypeKind::SmallInt => "SMALLINT".into(),
            CanonicalTypeKind::Int => "INTEGER".into(),
            CanonicalTypeKind::BigInt => "BIGINT".into(),
            CanonicalTypeKind::Float => "REAL".into(),
            CanonicalTypeKind::Double => "DOUBLE PRECISION".into(),
            CanonicalTypeKind::Decimal => format!("DECIMAL({p},{s})"),
            CanonicalTypeKind::Char => format!("CHAR({len})"),
            CanonicalTypeKind::Varchar => format!("VARCHAR({len})"),
            CanonicalTypeKind::Text | CanonicalTypeKind::Clob | CanonicalTypeKind::Xml => {
                "CLOB".into()
            }
            CanonicalTypeKind::Binary | CanonicalTypeKind::Varbinary | CanonicalTypeKind::Blob => {
                "BLOB".into()
            }
            CanonicalTypeKind::Date => "DATE".into(),
            CanonicalTypeKind::Time => "TIME".into(),
            CanonicalTypeKind::DateTime => "TIMESTAMP".into(),
            CanonicalTypeKind::TimestampTz => "TIMESTAMP WITH TIME ZONE".into(),
            CanonicalTypeKind::Json => "JSON".into(),
            CanonicalTypeKind::Uuid => "UUID".into(),
            CanonicalTypeKind::Unknown => "CLOB".into(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_and_maps_across_dialects() {
        let dec = normalize_type("NUMBER(18, 2)");
        assert_eq!(dec.kind, CanonicalTypeKind::Decimal);
        assert_eq!(map_type_to_dialect(&dec, DbType::PostgreSql), "NUMERIC(18,2)");
        assert_eq!(map_type_to_dialect(&dec, DbType::MySql), "DECIMAL(18,2)");
        assert_eq!(map_type_to_dialect(&dec, DbType::ClickHouse), "Decimal(18,2)");

        let big_vc = normalize_type("VARCHAR(8000)");
        assert_eq!(map_type_to_dialect(&big_vc, DbType::Oracle), "CLOB");
        assert_eq!(map_type_to_dialect(&big_vc, DbType::SqlServer), "NVARCHAR(MAX)");
        assert_eq!(map_type_to_dialect(&big_vc, DbType::Sqlite), "TEXT");
    }
}
