use serde::{Deserialize, Serialize};
use zql_core::DbType;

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

/// Unwrap ClickHouse type wrappers such as `Nullable(...)` and `LowCardinality(...)`.
fn unwrap_clickhouse_wrappers(raw_lower: &str) -> &str {
    let mut cur = raw_lower.trim();
    loop {
        let unwrapped = cur
            .strip_prefix("nullable(")
            .and_then(|s| s.strip_suffix(')'))
            .or_else(|| {
                cur.strip_prefix("lowcardinality(")
                    .and_then(|s| s.strip_suffix(')'))
            })
            .map(str::trim);
        match unwrapped {
            Some(next) if !next.is_empty() => cur = next,
            _ => return cur,
        }
    }
}

/// Strip trailing MySQL numeric modifiers (`unsigned`, `signed`, `zerofill`) from a base type name,
/// returning `(cleaned_base, is_unsigned)`.
fn strip_mysql_modifiers(base: &str) -> (String, bool) {
    let mut is_unsigned = false;
    let parts: Vec<&str> = base
        .split_whitespace()
        .filter(|w| {
            if *w == "unsigned" {
                is_unsigned = true;
                false
            } else {
                !matches!(*w, "signed" | "zerofill")
            }
        })
        .collect();
    (parts.join(" "), is_unsigned)
}

/// Normalize a source database column type string into a `CanonicalType`.
pub fn normalize_type(raw: &str) -> CanonicalType {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    let unwrapped = unwrap_clickhouse_wrappers(&lower);
    let (raw_base, params, suffix) = match unwrapped.split_once('(') {
        Some((b, rest)) => match rest.split_once(')') {
            Some((p, after)) => (b.trim(), p.trim(), after.trim()),
            None => (b.trim(), rest.trim(), ""),
        },
        None => (unwrapped, "", ""),
    };
    // Preserve modifiers appearing after `(...)` such as `TIMESTAMP(6) WITH TIME ZONE`
    // or `INT(11) UNSIGNED` / `DECIMAL(12, 2) UNSIGNED`.
    let combined_base = if suffix.is_empty() {
        raw_base.to_string()
    } else {
        format!("{raw_base} {suffix}")
    };
    let (base, is_unsigned) = strip_mysql_modifiers(&combined_base);
    let params_is_max = params.eq_ignore_ascii_case("max");
    let nums: Vec<u32> = params
        .split(',')
        .filter_map(|p| p.split_whitespace().next()?.parse::<u32>().ok())
        .collect();

    let (kind, length, precision, scale) = match base.as_str() {
        "bool" | "boolean" | "bit" => (CanonicalTypeKind::Boolean, None, None, None),
        "tinyint" | "int1" => {
            if nums.first() == Some(&1) && !is_unsigned {
                (CanonicalTypeKind::Boolean, None, None, None)
            } else if is_unsigned {
                // MySQL TINYINT UNSIGNED (0..255) exceeds signed 8-bit (-128..127)
                (CanonicalTypeKind::SmallInt, None, None, None)
            } else {
                (CanonicalTypeKind::TinyInt, None, None, None)
            }
        }
        "smallint" | "int2" | "smallserial" | "int16" => {
            if is_unsigned {
                // SMALLINT UNSIGNED (0..65535) exceeds signed 16-bit (-32768..32767)
                (CanonicalTypeKind::Int, None, None, None)
            } else {
                (CanonicalTypeKind::SmallInt, None, None, None)
            }
        }
        "uint8" => (CanonicalTypeKind::SmallInt, None, None, None),
        "int" | "integer" | "int4" | "serial" | "int32" => {
            if is_unsigned {
                // INT UNSIGNED (0..4.29B) exceeds signed 32-bit INT
                (CanonicalTypeKind::BigInt, None, None, None)
            } else {
                (CanonicalTypeKind::Int, None, None, None)
            }
        }
        "mediumint" | "uint16" => (CanonicalTypeKind::Int, None, None, None),
        "bigint" | "int8" | "bigserial" | "int64" => {
            if is_unsigned {
                // BIGINT UNSIGNED (0..1.84e19) exceeds signed 64-bit BIGINT
                (CanonicalTypeKind::Decimal, None, Some(20), Some(0))
            } else {
                (CanonicalTypeKind::BigInt, None, None, None)
            }
        }
        "uint32" => (CanonicalTypeKind::BigInt, None, None, None),
        "uint64" => (CanonicalTypeKind::Decimal, None, Some(20), Some(0)),
        "int128" | "uint128" | "int256" | "uint256" => {
            (CanonicalTypeKind::Decimal, None, Some(38), Some(0))
        }
        "float" | "real" | "float4" | "binary_float" | "float32" => {
            (CanonicalTypeKind::Float, None, None, None)
        }
        "double" | "double precision" | "float8" | "binary_double" | "float64" => {
            (CanonicalTypeKind::Double, None, None, None)
        }
        // ClickHouse Decimal32/64/128/256(S) take fixed precision and a single scale argument S
        "decimal32" => (
            CanonicalTypeKind::Decimal,
            None,
            Some(9),
            Some(nums.first().copied().unwrap_or(0)),
        ),
        "decimal64" => (
            CanonicalTypeKind::Decimal,
            None,
            Some(18),
            Some(nums.first().copied().unwrap_or(0)),
        ),
        "decimal128" => (
            CanonicalTypeKind::Decimal,
            None,
            Some(38),
            Some(nums.first().copied().unwrap_or(0)),
        ),
        "decimal256" => (
            CanonicalTypeKind::Decimal,
            None,
            Some(76),
            Some(nums.first().copied().unwrap_or(0)),
        ),
        "decimal" | "numeric" | "number" | "dec" | "money" | "smallmoney" => (
            CanonicalTypeKind::Decimal,
            None,
            nums.first().copied(),
            nums.get(1).copied(),
        ),
        "char" | "nchar" | "character" | "bpchar" | "fixedstring" => {
            (CanonicalTypeKind::Char, nums.first().copied(), None, None)
        }
        "string" => {
            // ClickHouse unbounded String must map to Text (never truncated to VARCHAR(255))
            (CanonicalTypeKind::Text, None, None, None)
        }
        "varchar" | "varchar2" | "nvarchar" | "nvarchar2" | "character varying" => {
            // VARCHAR(MAX), NVARCHAR(MAX), and bare unbounded VARCHAR map to Text (avoid 255 truncation)
            if params_is_max || nums.is_empty() {
                (CanonicalTypeKind::Text, None, None, None)
            } else {
                (
                    CanonicalTypeKind::Varchar,
                    nums.first().copied(),
                    None,
                    None,
                )
            }
        }
        "text" | "tinytext" | "mediumtext" | "longtext" | "ntext" => {
            (CanonicalTypeKind::Text, None, None, None)
        }
        "clob" | "nclob" | "long" => (CanonicalTypeKind::Clob, None, None, None),
        "binary" => (CanonicalTypeKind::Binary, nums.first().copied(), None, None),
        "bytea" => (CanonicalTypeKind::Blob, None, None, None),
        "varbinary" | "raw" => {
            if params_is_max || nums.is_empty() {
                (CanonicalTypeKind::Blob, None, None, None)
            } else {
                (
                    CanonicalTypeKind::Varbinary,
                    nums.first().copied(),
                    None,
                    None,
                )
            }
        }
        "blob" | "tinyblob" | "mediumblob" | "longblob" | "image" => {
            (CanonicalTypeKind::Blob, None, None, None)
        }
        "date" | "date32" => (CanonicalTypeKind::Date, None, None, None),
        "time" | "time without time zone" | "time with time zone" | "timetz" => {
            (CanonicalTypeKind::Time, None, None, None)
        }
        "datetime"
        | "datetime2"
        | "datetime64"
        | "smalldatetime"
        | "timestamp"
        | "timestamp without time zone" => (CanonicalTypeKind::DateTime, None, None, None),
        "timestamptz"
        | "timestamp with time zone"
        | "datetimeoffset"
        | "timestamp with local time zone" => (CanonicalTypeKind::TimestampTz, None, None, None),
        "json" | "jsonb" => (CanonicalTypeKind::Json, None, None, None),
        "uuid" | "uniqueidentifier" => (CanonicalTypeKind::Uuid, None, None, None),
        "xml" | "xmltype" => (CanonicalTypeKind::Xml, None, None, None),
        _ => (
            CanonicalTypeKind::Unknown,
            nums.first().copied(),
            None,
            None,
        ),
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
    let p = canonical.precision.unwrap_or(18).max(1);
    // When precision is explicitly specified without scale (e.g. Oracle `NUMBER(10)` / `NUMBER(3)`),
    // SQL semantics dictate scale = 0 (integer precision), never default 4!
    let s = match (canonical.precision, canonical.scale) {
        (Some(_), None) => 0,
        (_, Some(sc)) => sc,
        (None, None) => 4,
    }
    .min(p);
    let p38 = p.min(38);
    let s38 = s.min(p38);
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
            CanonicalTypeKind::Varchar => match canonical.length {
                Some(l) => format!("VARCHAR({l})"),
                None => "TEXT".into(),
            },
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
            CanonicalTypeKind::Decimal => {
                let pm = p.min(65);
                let sm = s.min(pm.min(30));
                format!("DECIMAL({pm},{sm})")
            }
            CanonicalTypeKind::Char => format!("CHAR({})", len.min(255)),
            CanonicalTypeKind::Varchar => match canonical.length {
                Some(l) if l <= 16383 => format!("VARCHAR({l})"),
                _ => "LONGTEXT".into(),
            },
            CanonicalTypeKind::Text | CanonicalTypeKind::Clob | CanonicalTypeKind::Xml => {
                "LONGTEXT".into()
            }
            CanonicalTypeKind::Binary => format!("BINARY({})", len.min(255)),
            CanonicalTypeKind::Varbinary => match canonical.length {
                Some(l) if l <= 16383 => format!("VARBINARY({l})"),
                _ => "LONGBLOB".into(),
            },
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
            CanonicalTypeKind::Decimal => format!("NUMBER({p38},{s38})"),
            CanonicalTypeKind::Char => format!("CHAR({})", len.min(2000)),
            CanonicalTypeKind::Varchar => match canonical.length {
                Some(l) if l <= 4000 => format!("VARCHAR2({l})"),
                _ => "CLOB".into(),
            },
            CanonicalTypeKind::Text
            | CanonicalTypeKind::Clob
            | CanonicalTypeKind::Json
            | CanonicalTypeKind::Xml => "CLOB".into(),
            CanonicalTypeKind::Binary | CanonicalTypeKind::Varbinary => match canonical.length {
                Some(l) if l <= 2000 => format!("RAW({l})"),
                _ => "BLOB".into(),
            },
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
            CanonicalTypeKind::Decimal => format!("DECIMAL({p38},{s38})"),
            CanonicalTypeKind::Char => format!("NCHAR({})", len.min(4000)),
            CanonicalTypeKind::Varchar => match canonical.length {
                Some(l) if l <= 4000 => format!("NVARCHAR({l})"),
                _ => "NVARCHAR(MAX)".into(),
            },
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
            CanonicalTypeKind::Decimal => format!("Decimal({p38},{s38})"),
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
            CanonicalTypeKind::Varchar => match canonical.length {
                Some(l) => format!("VARCHAR({l})"),
                None => "CLOB".into(),
            },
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
        assert_eq!(
            map_type_to_dialect(&dec, DbType::PostgreSql),
            "NUMERIC(18,2)"
        );
        assert_eq!(map_type_to_dialect(&dec, DbType::MySql), "DECIMAL(18,2)");
        assert_eq!(
            map_type_to_dialect(&dec, DbType::ClickHouse),
            "Decimal(18,2)"
        );

        let big_vc = normalize_type("VARCHAR(8000)");
        assert_eq!(map_type_to_dialect(&big_vc, DbType::Oracle), "CLOB");
        assert_eq!(
            map_type_to_dialect(&big_vc, DbType::SqlServer),
            "NVARCHAR(MAX)"
        );
        assert_eq!(map_type_to_dialect(&big_vc, DbType::Sqlite), "TEXT");
    }

    #[test]
    fn bug28_unwraps_clickhouse_wrappers_and_mysql_unsigned() {
        let ch_i32 = normalize_type("Nullable(Int32)");
        assert_eq!(ch_i32.kind, CanonicalTypeKind::Int);
        assert_eq!(map_type_to_dialect(&ch_i32, DbType::PostgreSql), "INTEGER");

        let ch_str = normalize_type("LowCardinality(Nullable(String))");
        assert_eq!(ch_str.kind, CanonicalTypeKind::Text);
        assert_eq!(map_type_to_dialect(&ch_str, DbType::PostgreSql), "TEXT");
        assert_eq!(map_type_to_dialect(&ch_str, DbType::MySql), "LONGTEXT");

        let ch_dec = normalize_type("Nullable(Decimal(18, 4))");
        assert_eq!(ch_dec.kind, CanonicalTypeKind::Decimal);
        assert_eq!(ch_dec.precision, Some(18));
        assert_eq!(ch_dec.scale, Some(4));

        let ch_dt = normalize_type("Nullable(DateTime64(3, 'UTC'))");
        assert_eq!(ch_dt.kind, CanonicalTypeKind::DateTime);

        let ch_u32 = normalize_type("UInt32");
        assert_eq!(ch_u32.kind, CanonicalTypeKind::BigInt);

        // Unsigned integers promote to wider signed/decimal types to avoid overflow
        let my_int = normalize_type("int unsigned");
        assert_eq!(my_int.kind, CanonicalTypeKind::BigInt);
        assert_eq!(map_type_to_dialect(&my_int, DbType::PostgreSql), "BIGINT");

        let my_big = normalize_type("BIGINT UNSIGNED ZEROFILL");
        assert_eq!(my_big.kind, CanonicalTypeKind::Decimal);
        assert_eq!(my_big.precision, Some(20));
        assert_eq!(my_big.scale, Some(0));
        assert_eq!(
            map_type_to_dialect(&my_big, DbType::PostgreSql),
            "NUMERIC(20,0)"
        );

        let my_dec = normalize_type("DECIMAL(12, 2) UNSIGNED");
        assert_eq!(my_dec.kind, CanonicalTypeKind::Decimal);
        assert_eq!(my_dec.precision, Some(12));
        assert_eq!(my_dec.scale, Some(2));
    }

    #[test]
    fn p1_11_fixes_number_scale_unbounded_varchar_unsigned_overflow_and_timestamp_tz() {
        // NUMBER(p) without scale -> scale = 0 (never default 4 / invalid NUMERIC(3,4))
        let num3 = normalize_type("NUMBER(3)");
        assert_eq!(
            map_type_to_dialect(&num3, DbType::PostgreSql),
            "NUMERIC(3,0)"
        );
        assert_eq!(map_type_to_dialect(&num3, DbType::MySql), "DECIMAL(3,0)");
        let num10 = normalize_type("NUMBER(10)");
        assert_eq!(
            map_type_to_dialect(&num10, DbType::PostgreSql),
            "NUMERIC(10,0)"
        );

        // Unbounded VARCHAR(MAX) / NVARCHAR(MAX) / bare VARCHAR / ClickHouse String -> Text (no 255 truncation)
        for raw in [
            "VARCHAR(MAX)",
            "NVARCHAR(MAX)",
            "VARCHAR",
            "CHARACTER VARYING",
            "String",
        ] {
            let ct = normalize_type(raw);
            assert_eq!(ct.kind, CanonicalTypeKind::Text, "{raw}");
            assert_eq!(
                map_type_to_dialect(&ct, DbType::PostgreSql),
                "TEXT",
                "{raw}"
            );
            assert_eq!(map_type_to_dialect(&ct, DbType::Oracle), "CLOB", "{raw}");
            assert_eq!(map_type_to_dialect(&ct, DbType::MySql), "LONGTEXT", "{raw}");
            assert_eq!(map_type_to_dialect(&ct, DbType::H2), "CLOB", "{raw}");
        }

        // ClickHouse UInt64 and MySQL INT(11) UNSIGNED / TINYINT UNSIGNED / SMALLINT UNSIGNED
        let u64_t = normalize_type("UInt64");
        assert_eq!(
            map_type_to_dialect(&u64_t, DbType::PostgreSql),
            "NUMERIC(20,0)"
        );
        assert_eq!(map_type_to_dialect(&u64_t, DbType::Oracle), "NUMBER(20,0)");
        assert_eq!(
            normalize_type("INT(11) UNSIGNED").kind,
            CanonicalTypeKind::BigInt
        );
        assert_eq!(
            normalize_type("SMALLINT UNSIGNED").kind,
            CanonicalTypeKind::Int
        );
        assert_eq!(
            normalize_type("TINYINT UNSIGNED").kind,
            CanonicalTypeKind::SmallInt
        );

        // ClickHouse Decimal64(4) -> precision 18, scale 4 (not precision 4!)
        let ch_d64 = normalize_type("Decimal64(4)");
        assert_eq!(
            map_type_to_dialect(&ch_d64, DbType::PostgreSql),
            "NUMERIC(18,4)"
        );

        // TIMESTAMP(6) WITH TIME ZONE preserves timezone (roundtrips own Oracle output!)
        let ts_tz = normalize_type("TIMESTAMP(6) WITH TIME ZONE");
        assert_eq!(ts_tz.kind, CanonicalTypeKind::TimestampTz);
        assert_eq!(
            map_type_to_dialect(&ts_tz, DbType::PostgreSql),
            "TIMESTAMPTZ"
        );
        assert_eq!(
            map_type_to_dialect(&ts_tz, DbType::SqlServer),
            "DATETIMEOFFSET"
        );
        assert_eq!(
            map_type_to_dialect(&ts_tz, DbType::Oracle),
            "TIMESTAMP(6) WITH TIME ZONE"
        );
        let ts_ltz = normalize_type("TIMESTAMP(6) WITH LOCAL TIME ZONE");
        assert_eq!(ts_ltz.kind, CanonicalTypeKind::TimestampTz);
    }
}
