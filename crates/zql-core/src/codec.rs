use crate::error::{ErrorCode, ZqlError, ZqlResult};
use crate::i18n::{CoreMsg, messages};
use crate::models::CellValue;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::collections::BTreeMap;

type HmacSha256 = Hmac<Sha256>;

fn verify_and_decode<T: for<'de> Deserialize<'de>>(
    token: &str,
    key: &[u8; 32],
    kind: CoreMsg,
) -> ZqlResult<T> {
    let Some((payload_b64, sig_b64)) = token.split_once('.') else {
        return Err(ZqlError::bad_request(
            messages::format_token_invalid_format(kind),
        ));
    };
    let expected_sig = URL_SAFE_NO_PAD
        .decode(sig_b64)
        .map_err(|_| ZqlError::bad_request(messages::format_token_invalid_sig_encoding(kind)))?;
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC accepts any key size");
    mac.update(payload_b64.as_bytes());
    mac.verify_slice(&expected_sig).map_err(|_| {
        ZqlError::forbidden(
            ErrorCode::AccessDenied,
            messages::format_token_sig_verify_failed(kind),
        )
    })?;
    let bytes = URL_SAFE_NO_PAD
        .decode(payload_b64)
        .map_err(|_| ZqlError::bad_request(messages::format_token_payload_decode_failed(kind)))?;
    serde_json::from_slice(&bytes)
        .map_err(|_| ZqlError::bad_request(messages::format_token_payload_invalid(kind)))
}

fn encode_signed<T: Serialize>(value: &T, key: &[u8; 32]) -> ZqlResult<String> {
    let json = serde_json::to_vec(value)
        .map_err(|e| ZqlError::internal(messages::format_token_serialize_failed(e)))?;
    let payload_b64_len = json.len().div_ceil(3) * 4;
    // payload_b64 + '.' (1) + HMAC-SHA256 URL_SAFE_NO_PAD (43)
    let mut token = String::with_capacity(payload_b64_len + 44);
    URL_SAFE_NO_PAD.encode_string(&json, &mut token);
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC accepts any key size");
    mac.update(token.as_bytes());
    let sig = mac.finalize().into_bytes();
    token.push('.');
    URL_SAFE_NO_PAD.encode_string(sig, &mut token);
    Ok(token)
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RowLocatorPayload {
    pub connection_id: i64,
    pub schema_name: Option<String>,
    pub table_name: String,
    pub keys: Vec<(String, CellValue)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub key_is_binary: Vec<bool>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub original_binary_cols: BTreeMap<String, bool>,
}

/// HMAC-SHA256 signed opaque row locator token so UI clients never forge primary key updates.
pub struct RowLocatorCodec;

impl RowLocatorCodec {
    pub fn encode(payload: &RowLocatorPayload, key: &[u8; 32]) -> ZqlResult<String> {
        encode_signed(payload, key)
    }

    pub fn decode(token: &str, key: &[u8; 32]) -> ZqlResult<RowLocatorPayload> {
        verify_and_decode(token, key, CoreMsg::TokenKindRowLocator)
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TableCursorPayload {
    pub connection_id: i64,
    pub schema_name: Option<String>,
    pub table_name: String,
    pub direction: CursorDirection,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query_hash: Option<String>,
    pub boundary_values: Vec<(String, CellValue)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub boundary_is_binary: Vec<bool>,
    pub offset: Option<usize>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CursorDirection {
    Next,
    Prev,
}

/// HMAC-SHA256 signed opaque keyset pagination cursor.
pub struct TableCursorCodec;

impl TableCursorCodec {
    pub fn encode(payload: &TableCursorPayload, key: &[u8; 32]) -> ZqlResult<String> {
        encode_signed(payload, key)
    }

    pub fn decode(token: &str, key: &[u8; 32]) -> ZqlResult<TableCursorPayload> {
        verify_and_decode(token, key, CoreMsg::TokenKindTableCursor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: [u8; 32] = [0x42; 32];
    const WRONG_KEY: [u8; 32] = [0x99; 32];

    #[test]
    fn row_locator_roundtrip_and_tamper_rejection() {
        let payload = RowLocatorPayload {
            connection_id: 7,
            schema_name: Some("public".into()),
            table_name: "orders".into(),
            keys: vec![
                ("id".into(), CellValue::Int(1234567890123456789)),
                ("tenant".into(), CellValue::String("cn".into())),
            ],
            key_is_binary: vec![false, false],
            original_binary_cols: BTreeMap::from([
                ("raw_blob".into(), true),
                ("raw_text".into(), false),
            ]),
        };
        let token = RowLocatorCodec::encode(&payload, &KEY).unwrap();
        let decoded = RowLocatorCodec::decode(&token, &KEY).unwrap();
        assert_eq!(decoded, payload);

        // Legacy payload JSON without new optional fields deserializes cleanly.
        let legacy_json =
            r#"{"connectionId":7,"schemaName":"public","tableName":"orders","keys":[["id",1]]}"#;
        let legacy: RowLocatorPayload = serde_json::from_str(legacy_json).unwrap();
        assert!(legacy.key_is_binary.is_empty());
        assert!(legacy.original_binary_cols.is_empty());

        // Wrong key rejected
        assert_eq!(
            RowLocatorCodec::decode(&token, &WRONG_KEY)
                .unwrap_err()
                .code,
            ErrorCode::AccessDenied
        );
        // Tampered payload rejected
        let tampered = format!("A{}", &token[1..]);
        assert!(RowLocatorCodec::decode(&tampered, &KEY).is_err());
    }

    #[test]
    fn cursor_roundtrip_and_invalid_format() {
        let cursor = TableCursorPayload {
            connection_id: 3,
            schema_name: None,
            table_name: "users".into(),
            direction: CursorDirection::Next,
            query_hash: None,
            boundary_values: vec![("id".into(), CellValue::Int(500))],
            boundary_is_binary: vec![true],
            offset: None,
        };
        let token = TableCursorCodec::encode(&cursor, &KEY).unwrap();
        assert_eq!(TableCursorCodec::decode(&token, &KEY).unwrap(), cursor);
        assert!(TableCursorCodec::decode("not-a-valid-token", &KEY).is_err());
    }
}
