//! Byte-compatible JSON-RPC 2.0 wire types matching `crates/zql-engine/src/drivers/agent.rs`
//! and `agents/jdbc-agent/` protocol extensions.

use crate::i18n::{self, Locale};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};
use std::fmt;

fn deserialize_optional_locale<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let val = Option::<Value>::deserialize(deserializer)?;
    Ok(match val {
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s),
        _ => None,
    })
}

pub const PROTOCOL_VERSION: &str = "2.0";
pub const MAX_EXTRA_RESULT_SETS: usize = 20;

/// Typed cell value that distinguishes `NULL` from empty string `""`.
/// Wire-identical to `zql_core::CellValue`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(untagged)]
pub enum CellValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    String(String),
}

impl CellValue {
    pub fn as_text(&self) -> Option<String> {
        match self {
            Self::Null => None,
            Self::Bool(b) => Some(b.to_string()),
            Self::Int(n) => Some(n.to_string()),
            Self::Float(f) => Some(f.to_string()),
            Self::String(s) => Some(s.clone()),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ResultColumn {
    pub key: String,
    pub label: String,
    pub type_name: Option<String>,
    pub nullable: bool,
    pub source_table: Option<String>,
    pub source_column: Option<String>,
    pub editable: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ResultSetPayload {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub columns: Vec<ResultColumn>,
    pub rows: Vec<Vec<CellValue>>,
    #[serde(default)]
    pub affected_rows: i64,
    #[serde(default)]
    pub has_more: bool,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct QueryResponsePayload {
    pub columns: Vec<ResultColumn>,
    pub rows: Vec<Vec<CellValue>>,
    pub affected_rows: i64,
    pub has_more: bool,
    pub warnings: Vec<String>,
    #[serde(default)]
    pub extra_result_sets: Vec<ResultSetPayload>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UpdateResponsePayload {
    pub affected_rows: i64,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseServerInfo {
    pub db_type: String,
    pub product_name: String,
    pub product_version: String,
    pub driver_name: String,
    pub current_namespace: Option<String>,
    pub current_user: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RawObjectSummary {
    pub schema_name: Option<String>,
    pub name: String,
    pub object_type: String,
    pub remarks: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ColumnInfo {
    pub name: String,
    pub type_name: String,
    pub column_size: Option<i32>,
    pub decimal_digits: Option<i32>,
    pub nullable: bool,
    pub default_value: Option<String>,
    pub primary_key: bool,
    pub auto_increment: bool,
    pub remarks: Option<String>,
    pub extra: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct IndexInfo {
    pub name: String,
    pub unique: bool,
    pub columns: Vec<String>,
    pub index_type: Option<String>,
    pub primary_key_backing: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForeignKeyInfo {
    pub name: Option<String>,
    pub column: String,
    pub referenced_schema: Option<String>,
    pub referenced_table: String,
    pub referenced_column: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct OpenSessionRequest {
    #[serde(default)]
    pub db_type: String,
    pub jdbc_url: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub default_schema: Option<String>,
    #[serde(default = "default_connect_timeout")]
    pub connect_timeout_secs: u64,
    #[serde(default, deserialize_with = "deserialize_optional_locale", skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
}

fn default_connect_timeout() -> u64 {
    10
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RoutineParamInput {
    pub name: String,
    #[serde(default = "default_param_mode")]
    pub mode: String,
    #[serde(default = "default_cell_null")]
    pub value: CellValue,
    #[serde(default)]
    pub sql_type: Option<String>,
    #[serde(default)]
    pub jdbc_type: Option<i32>,
}

fn default_param_mode() -> String {
    "IN".to_string()
}

fn default_cell_null() -> CellValue {
    CellValue::Null
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RoutineInvokeParams {
    pub session_id: String,
    #[serde(default = "default_routine_kind")]
    pub kind: String,
    #[serde(default, alias = "namespace")]
    pub schema_name: Option<String>,
    pub name: String,
    #[serde(default)]
    pub params: Vec<RoutineParamInput>,
    #[serde(default = "default_routine_max_rows")]
    pub max_rows: usize,
    #[serde(default = "default_routine_timeout")]
    pub timeout_secs: u64,
}

fn default_routine_kind() -> String {
    "PROCEDURE".to_string()
}

fn default_routine_max_rows() -> usize {
    5000
}

fn default_routine_timeout() -> u64 {
    60
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RoutineOutParam {
    pub name: String,
    pub value: CellValue,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RoutineInvokeResult {
    pub elapsed_ms: u64,
    pub return_value: Option<CellValue>,
    pub out_params: Vec<RoutineOutParam>,
    pub result_sets: Vec<ResultSetPayload>,
    pub output_lines: Vec<String>,
    pub warnings: Vec<String>,
    pub affected_rows: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RoutineParameterInfo {
    pub name: String,
    pub mode: String,
    pub type_name: String,
    pub jdbc_type: i32,
    pub ordinal_position: i32,
    pub nullable: bool,
    pub precision: Option<i32>,
    pub scale: Option<i32>,
    pub specific_name: Option<String>,
    pub remarks: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct JsonRpcRequest {
    #[serde(default)]
    pub jsonrpc: Option<String>,
    #[serde(default)]
    pub id: Option<Value>,
    pub method: String,
    #[serde(default)]
    pub params: Value,
    #[serde(default, deserialize_with = "deserialize_optional_locale", skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RpcError {
    pub code: i64,
    pub http_status: u16,
    pub message: String,
    pub details: Option<Value>,
}

impl RpcError {
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self {
            code: -32602,
            http_status: 400,
            message: message.into(),
            details: None,
        }
    }

    pub fn method_not_found(method: &str) -> Self {
        Self::method_not_found_for(i18n::current_locale(), method)
    }

    pub fn method_not_found_for(locale: Locale, method: &str) -> Self {
        Self {
            code: -32601,
            http_status: 400,
            message: i18n::method_not_found(locale, method),
            details: None,
        }
    }

    pub fn not_implemented(message: impl Into<String>) -> Self {
        Self {
            code: -32001,
            http_status: 501,
            message: message.into(),
            details: None,
        }
    }

    pub fn not_implemented_with_details(message: impl Into<String>, details: Value) -> Self {
        Self {
            code: -32001,
            http_status: 501,
            message: message.into(),
            details: Some(details),
        }
    }

    pub fn bad_gateway(message: impl Into<String>) -> Self {
        Self {
            code: -32002,
            http_status: 502,
            message: message.into(),
            details: None,
        }
    }

    pub fn timeout(message: impl Into<String>) -> Self {
        Self {
            code: -32008,
            http_status: 408,
            message: message.into(),
            details: None,
        }
    }

    pub fn cancelled(message: impl Into<String>) -> Self {
        Self {
            code: -32009,
            http_status: 409,
            message: message.into(),
            details: None,
        }
    }

    pub fn sql_error(message: impl Into<String>) -> Self {
        Self {
            code: -32000,
            http_status: 400,
            message: message.into(),
            details: None,
        }
    }

    pub fn to_response_value(&self, id: Option<Value>) -> Value {
        let mut data = serde_json::Map::new();
        data.insert("httpStatus".to_string(), json!(self.http_status));
        if let Some(ref extra) = self.details {
            data.insert("details".to_string(), extra.clone());
        }
        json!({
            "jsonrpc": "2.0",
            "id": id.unwrap_or(Value::Null),
            "error": {
                "code": self.code,
                "message": self.message,
                "data": Value::Object(data),
            }
        })
    }
}

impl fmt::Display for RpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}/{}] {}", self.code, self.http_status, self.message)
    }
}

impl std::error::Error for RpcError {}

pub type RpcResult<T> = Result<T, RpcError>;

pub fn success_response(id: Option<Value>, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id.unwrap_or(Value::Null),
        "result": result,
    })
}
