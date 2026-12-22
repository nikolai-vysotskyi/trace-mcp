// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Minimal MCP JSON-RPC 2.0 protocol constants and envelope helpers.

use std::borrow::Cow;
use std::fmt;

use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

pub const JSONRPC_VERSION: &str = "2.0";
/// Newest MCP protocol revision this scaffold speaks.
pub const LATEST_PROTOCOL_VERSION: &str = "2025-06-18";
/// Protocol revisions accepted from clients in `initialize` (echoed back).
pub const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

pub const SERVER_NAME: &str = "trace";
pub const SERVER_TITLE: &str = "Trace — Code Intelligence";
pub const SERVER_WEBSITE_URL: &str = "https://trace-mcp.com";
pub const SERVER_DESCRIPTION: &str = "Precomputed code graph for AI agents: symbol search, file outlines, call graphs, and change-impact analysis, served instead of raw file reads. Not a distributed-tracing or logging server.";
pub const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

/// JSON-RPC error codes used by the server.
pub mod error_codes {
    pub const PARSE_ERROR: i64 = -32700;
    pub const INVALID_REQUEST: i64 = -32600;
    pub const METHOD_NOT_FOUND: i64 = -32601;
    pub const INVALID_PARAMS: i64 = -32602;
    pub const INTERNAL_ERROR: i64 = -32603;
}

/// Incoming JSON-RPC message (request or notification).
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct JsonRpcMessage {
    #[serde(default)]
    pub jsonrpc: Option<String>,
    #[serde(default)]
    pub id: Option<Value>,
    #[serde(default)]
    pub method: Option<String>,
    #[serde(default)]
    pub params: Option<Value>,
}

impl JsonRpcMessage {
    /// True when the message expects a response.
    pub fn is_request(&self) -> bool {
        self.id.is_some()
    }
}

/// Build a successful JSON-RPC response.
pub fn success(id: Value, result: Value) -> Value {
    let mut response = Map::with_capacity(3);
    response.insert("jsonrpc".into(), Value::String(JSONRPC_VERSION.to_string()));
    response.insert("id".into(), id);
    response.insert("result".into(), result);
    Value::Object(response)
}

/// Build a JSON-RPC error response.
pub fn error(id: Value, code: i64, message: &str, data: Option<Value>) -> Value {
    let mut err = Map::with_capacity(if data.is_some() { 3 } else { 2 });
    err.insert("code".into(), Value::Number(code.into()));
    err.insert("message".into(), Value::String(message.to_string()));
    if let Some(data) = data {
        err.insert("data".into(), data);
    }
    let mut response = Map::with_capacity(3);
    response.insert("jsonrpc".into(), Value::String(JSONRPC_VERSION.to_string()));
    response.insert("id".into(), id);
    response.insert("error".into(), Value::Object(err));
    Value::Object(response)
}

/// Choose the protocol version to answer `initialize` with.
pub fn negotiated_protocol_version(requested: Option<&str>) -> String {
    negotiated_protocol_version_static(requested).to_string()
}

/// Borrowed form of [`negotiated_protocol_version`]: all accepted versions are
/// static literals, so negotiation never needs a `String` allocation.
pub(crate) fn negotiated_protocol_version_static(requested: Option<&str>) -> &'static str {
    match requested {
        Some(version) => SUPPORTED_PROTOCOL_VERSIONS
            .iter()
            .copied()
            .find(|candidate| *candidate == version)
            .unwrap_or(LATEST_PROTOCOL_VERSION),
        None => LATEST_PROTOCOL_VERSION,
    }
}

/// Default `instructions` string returned by `initialize`.
pub fn server_instructions() -> String {
    "trace-mcp (Rust scaffold): precomputed code graph MCP server. Use get_outline for a file's symbols, \
     get_symbol for one symbol's source, and search for symbol lookup instead of raw file reads. \
     Lexical search only in this scaffold; AI/semantic tools are not present yet."
        .to_string()
}

// ── Direct-to-buffer wire envelope writers ────────────────────────────────
//
// These serialize borrowed fields straight into a byte buffer (or a reusable
// buffer) without building intermediate `Value` envelopes. Field declaration
// order matches `success` / `error` / `text_content_result` map insertion order,
// producing byte-identical JSON.

pub(crate) fn write_value_to_vec(out: &mut Vec<u8>, value: &Value) {
    // `Vec<u8>`'s `io::Write` implementation is infallible and `Value` is always
    // representable as JSON.
    serde_json::to_writer(&mut *out, value).expect("serialize JSON value to Vec<u8>");
}

/// Write `{"jsonrpc":"2.0","id":...,"result":<result_json>}` for pre-serialized
/// `result_json` bytes.
pub(crate) fn write_success_raw_result(out: &mut Vec<u8>, id: &Value, result_json: &[u8]) {
    out.extend_from_slice(b"{\"jsonrpc\":\"2.0\",\"id\":");
    write_value_to_vec(out, id);
    out.extend_from_slice(b",\"result\":");
    out.extend_from_slice(result_json);
    out.push(b'}');
}

/// Write `{"jsonrpc":"2.0","id":...,"result":...}` borrowing `id` and `result`.
pub(crate) fn write_success_value_result(out: &mut Vec<u8>, id: &Value, result: &Value) {
    out.extend_from_slice(b"{\"jsonrpc\":\"2.0\",\"id\":");
    write_value_to_vec(out, id);
    out.extend_from_slice(b",\"result\":");
    write_value_to_vec(out, result);
    out.push(b'}');
}

#[derive(Serialize)]
struct ToolTextContent<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    text: &'a str,
}

#[derive(Serialize)]
struct ToolTextResult<'a> {
    content: [ToolTextContent<'a>; 1],
    #[serde(rename = "isError")]
    is_error: bool,
}

/// Serialize the `result` payload of `tools/call`: `{ content: [{ type, text }], isError }`.
pub(crate) fn write_text_result_payload(out: &mut Vec<u8>, text: &str, is_error: bool) {
    let payload = ToolTextResult {
        content: [ToolTextContent { kind: "text", text }],
        is_error,
    };
    serde_json::to_writer(&mut *out, &payload).expect("serialize tool text result to Vec<u8>");
}

/// Write `{"jsonrpc":"2.0","id":...,"result":{content:[...],isError:...}}` from borrowed `text`.
pub(crate) fn write_success_text_result(out: &mut Vec<u8>, id: &Value, text: &str, is_error: bool) {
    out.extend_from_slice(b"{\"jsonrpc\":\"2.0\",\"id\":");
    write_value_to_vec(out, id);
    out.extend_from_slice(b",\"result\":");
    write_text_result_payload(out, text, is_error);
    out.push(b'}');
}

#[derive(Serialize)]
struct DetailData<'a> {
    detail: &'a str,
}

#[derive(Serialize)]
struct AvailableData<'a> {
    available: &'a [&'static str],
}

#[derive(Serialize)]
#[serde(untagged)]
enum ErrorData<'a> {
    Detail(DetailData<'a>),
    Available(AvailableData<'a>),
}

#[derive(Serialize)]
struct ErrorBody<'a> {
    code: i64,
    message: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<ErrorData<'a>>,
}

#[derive(Serialize)]
struct ErrorEnvelope<'a> {
    jsonrpc: &'static str,
    id: &'a Value,
    error: ErrorBody<'a>,
}

pub(crate) enum ErrorDataRef<'a> {
    None,
    Detail(&'a str),
    Available(&'a [&'static str]),
}

/// Serialize an error envelope directly into `out` (same key order and escaping
/// as `error(id, code, message, data)`).
pub(crate) fn write_error_envelope(
    out: &mut Vec<u8>,
    id: &Value,
    code: i64,
    message: &str,
    data: ErrorDataRef<'_>,
) {
    let data = match data {
        ErrorDataRef::None => None,
        ErrorDataRef::Detail(detail) => Some(ErrorData::Detail(DetailData { detail })),
        ErrorDataRef::Available(available) => {
            Some(ErrorData::Available(AvailableData { available }))
        }
    };
    let envelope = ErrorEnvelope {
        jsonrpc: JSONRPC_VERSION,
        id,
        error: ErrorBody {
            code,
            message,
            data,
        },
    };
    serde_json::to_writer(&mut *out, &envelope).expect("serialize error envelope to Vec<u8>");
}

// ── Borrowed wire request parser ──────────────────────────────────────────
//
// Parses only the outer JSON-RPC object fields without allocating a full
// `Value` DOM for the envelope: `method` and `jsonrpc` borrow from the input
// slice when unescaped, and unknown fields are parsed and discarded. `params`
// and `id` become `Value` because tool handlers and envelope writers use them.
// All strings/numbers are parsed through `serde_json`'s regular value parser
// (never `IgnoredAny`) so syntax errors, number range errors, and surrogate
// escape errors match `serde_json::from_str::<Value>` byte-for-byte.

pub(crate) enum MethodField<'de> {
    Null,
    Str(Cow<'de, str>),
    Invalid(Value),
}

pub(crate) struct WireObject<'de> {
    pub id: Value,
    pub id_present: bool,
    pub method: MethodField<'de>,
    pub jsonrpc: MethodField<'de>,
    pub method_pos: usize,
    pub jsonrpc_pos: usize,
    pub params: Value,
}

// Kept inline on purpose: `Box`ing `WireObject` would add a heap allocation to
// every parsed request, and `WireMessage` lives only on the stack for one call.
#[allow(clippy::large_enum_variant)]
pub(crate) enum WireMessage<'de> {
    NonObject,
    Object(WireObject<'de>),
}

pub(crate) fn parse_wire_message(input: &str) -> serde_json::Result<WireMessage<'_>> {
    serde_json::from_str(input)
}

#[derive(Clone, Copy)]
enum FieldKey {
    JsonRpc,
    Id,
    Method,
    Params,
    Other,
}

struct FieldKeyVisitor;

impl Visitor<'_> for FieldKeyVisitor {
    type Value = FieldKey;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON object key")
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<FieldKey, E> {
        Ok(match value {
            "jsonrpc" => FieldKey::JsonRpc,
            "id" => FieldKey::Id,
            "method" => FieldKey::Method,
            "params" => FieldKey::Params,
            _ => FieldKey::Other,
        })
    }
}

impl<'de> Deserialize<'de> for FieldKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_str(FieldKeyVisitor)
    }
}

struct MethodFieldVisitor;

impl<'de> Visitor<'de> for MethodFieldVisitor {
    type Value = MethodField<'de>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("any JSON value")
    }

    fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
        Ok(MethodField::Null)
    }

    fn visit_borrowed_str<E: de::Error>(self, v: &'de str) -> Result<Self::Value, E> {
        Ok(MethodField::Str(Cow::Borrowed(v)))
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
        Ok(MethodField::Str(Cow::Owned(v.to_owned())))
    }

    fn visit_string<E: de::Error>(self, v: String) -> Result<Self::Value, E> {
        Ok(MethodField::Str(Cow::Owned(v)))
    }

    fn visit_bool<E: de::Error>(self, v: bool) -> Result<Self::Value, E> {
        Ok(MethodField::Invalid(Value::Bool(v)))
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
        Ok(MethodField::Invalid(Value::from(v)))
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
        Ok(MethodField::Invalid(Value::from(v)))
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Self::Value, E> {
        Ok(MethodField::Invalid(Value::from(v)))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut items = Vec::new();
        while let Some(item) = seq.next_element::<Value>()? {
            items.push(item);
        }
        Ok(MethodField::Invalid(Value::Array(items)))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut obj = Map::new();
        while let Some((key, value)) = map.next_entry::<String, Value>()? {
            obj.insert(key, value);
        }
        Ok(MethodField::Invalid(Value::Object(obj)))
    }
}

impl<'de> Deserialize<'de> for MethodField<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(MethodFieldVisitor)
    }
}

struct WireMessageVisitor;

impl<'de> Visitor<'de> for WireMessageVisitor {
    type Value = WireMessage<'de>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON value")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut id: Value = Value::Null;
        let mut id_present = false;
        let mut method = MethodField::Null;
        let mut jsonrpc = MethodField::Null;
        let mut method_pos = usize::MAX;
        let mut jsonrpc_pos = usize::MAX;
        let mut params: Value = Value::Null;
        let mut pos_counter = 0usize;

        while let Some(key) = map.next_key::<FieldKey>()? {
            let pos = pos_counter;
            pos_counter += 1;
            match key {
                FieldKey::JsonRpc => {
                    let value = map.next_value::<MethodField<'de>>()?;
                    if jsonrpc_pos == usize::MAX {
                        jsonrpc_pos = pos;
                    }
                    jsonrpc = value;
                }
                FieldKey::Method => {
                    let value = map.next_value::<MethodField<'de>>()?;
                    if method_pos == usize::MAX {
                        method_pos = pos;
                    }
                    method = value;
                }
                FieldKey::Id => {
                    id_present = true;
                    id = map.next_value::<Value>()?;
                }
                FieldKey::Params => {
                    params = map.next_value::<Value>()?;
                }
                FieldKey::Other => {
                    let _: Value = map.next_value::<Value>()?;
                }
            }
        }

        Ok(WireMessage::Object(WireObject {
            id,
            id_present,
            method,
            jsonrpc,
            method_pos,
            jsonrpc_pos,
            params,
        }))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        // Drain and validate all elements so inner syntax/number errors and
        // trailing-character checks behave exactly like parsing a `Value` root.
        while seq.next_element::<Value>()?.is_some() {}
        Ok(WireMessage::NonObject)
    }

    fn visit_str<E: de::Error>(self, _v: &str) -> Result<Self::Value, E> {
        Ok(WireMessage::NonObject)
    }

    fn visit_borrowed_str<E: de::Error>(self, _v: &'de str) -> Result<Self::Value, E> {
        Ok(WireMessage::NonObject)
    }

    fn visit_string<E: de::Error>(self, _v: String) -> Result<Self::Value, E> {
        Ok(WireMessage::NonObject)
    }

    fn visit_bool<E: de::Error>(self, _v: bool) -> Result<Self::Value, E> {
        Ok(WireMessage::NonObject)
    }

    fn visit_i64<E: de::Error>(self, _v: i64) -> Result<Self::Value, E> {
        Ok(WireMessage::NonObject)
    }

    fn visit_u64<E: de::Error>(self, _v: u64) -> Result<Self::Value, E> {
        Ok(WireMessage::NonObject)
    }

    fn visit_f64<E: de::Error>(self, _v: f64) -> Result<Self::Value, E> {
        Ok(WireMessage::NonObject)
    }

    fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
        Ok(WireMessage::NonObject)
    }
}

impl<'de> Deserialize<'de> for WireMessage<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(WireMessageVisitor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn negotiated_version_static_matches_string() {
        for input in [
            None,
            Some("2025-06-18"),
            Some("2025-03-26"),
            Some("2024-11-05"),
            Some("1999-01-01"),
            Some(""),
        ] {
            assert_eq!(
                negotiated_protocol_version_static(input),
                negotiated_protocol_version(input)
            );
        }
    }

    #[test]
    fn direct_envelopes_are_byte_identical_to_value_envelopes() {
        let ids = [
            json!(1),
            json!(-5),
            json!(u64::MAX),
            json!(1.25),
            Value::Null,
            json!("id with \"quotes\" and ü\n"),
            json!([1, "a"]),
            json!({ "x": 1 }),
        ];
        for id in &ids {
            let mut raw = Vec::new();
            let result = json!({ "tools": [1, "ü", true], "nested": { "a": null } });
            write_success_raw_result(&mut raw, id, result.to_string().as_bytes());
            assert_eq!(
                String::from_utf8(raw).unwrap(),
                success(id.clone(), result).to_string()
            );

            for is_error in [false, true] {
                let mut buf = Vec::new();
                let text = "{\"a\":\"line\\nü\"} plain text";
                write_success_text_result(&mut buf, id, text, is_error);
                let expected = success(
                    id.clone(),
                    json!({ "content": [{ "type": "text", "text": text }], "isError": is_error }),
                );
                assert_eq!(String::from_utf8(buf).unwrap(), expected.to_string());
            }

            let messages = [
                "Parse error",
                "Invalid Request: missing method",
                "MCP error -32602: Prompt \"ü\" not found\n",
            ];
            for msg in messages {
                for code in [error_codes::PARSE_ERROR, error_codes::INVALID_PARAMS] {
                    let mut b0 = Vec::new();
                    write_error_envelope(&mut b0, id, code, msg, ErrorDataRef::None);
                    assert_eq!(
                        String::from_utf8(b0).unwrap(),
                        error(id.clone(), code, msg, None).to_string()
                    );

                    let mut b1 = Vec::new();
                    write_error_envelope(
                        &mut b1,
                        id,
                        code,
                        msg,
                        ErrorDataRef::Detail("bad \"type\"\n"),
                    );
                    assert_eq!(
                        String::from_utf8(b1).unwrap(),
                        error(
                            id.clone(),
                            code,
                            msg,
                            Some(json!({ "detail": "bad \"type\"\n" }))
                        )
                        .to_string()
                    );

                    let avail: &[&'static str] = &["search", "get_outline", "load_tools"];
                    let mut b2 = Vec::new();
                    write_error_envelope(&mut b2, id, code, msg, ErrorDataRef::Available(avail));
                    assert_eq!(
                        String::from_utf8(b2).unwrap(),
                        error(
                            id.clone(),
                            code,
                            msg,
                            Some(json!({ "available": ["search", "get_outline", "load_tools"] }))
                        )
                        .to_string()
                    );
                }
            }
        }
    }

    #[test]
    fn wire_parser_borrows_method_and_tracks_id_presence_and_order() {
        let msg =
            match parse_wire_message(r#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#).unwrap() {
                WireMessage::Object(o) => o,
                WireMessage::NonObject => panic!("expected object"),
            };
        assert!(msg.id_present);
        assert_eq!(msg.id, Value::Null);
        match msg.method {
            MethodField::Str(s) => assert!(matches!(s, Cow::Borrowed("ping"))),
            _ => panic!("expected borrowed method string"),
        }

        let notif = parse_wire_message(r#"{"method":"ping","params":{"a":1}}"#).unwrap();
        assert!(matches!(notif, WireMessage::Object(ref o) if !o.id_present));
        assert!(parse_wire_message("[1e999]").is_err());
        assert!(parse_wire_message(r#"{"extra":1e999,"id":1}"#).is_err());
        assert!(parse_wire_message("{} trailing").is_err());
        assert!(matches!(
            parse_wire_message("[1, 2]").unwrap(),
            WireMessage::NonObject
        ));
    }
}
