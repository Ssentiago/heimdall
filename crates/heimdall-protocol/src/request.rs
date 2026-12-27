use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use crate::response::{ErrorCode, ErrorObject, Response};
use crate::PROTOCOL_VERSION;

/// Maximum length of a correlation id.
const MAX_ID_CHARS: usize = 128;

/// Maximum length of a service identifier.
const MAX_SERVICE_ID_CHARS: usize = 64;

/// Client-chosen correlation id, echoed back in the matching response.
/// Control characters would break NDJSON framing and corrupt logs, so they
/// are rejected.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct RequestId(String);

impl RequestId {
    pub fn new(raw: &str) -> Result<Self, &'static str> {
        if raw.is_empty() {
            return Err("request id is empty");
        }
        if raw.chars().count() > MAX_ID_CHARS {
            return Err("request id is too long");
        }
        if raw.chars().any(char::is_control) {
            return Err("request id contains control characters");
        }
        Ok(Self(raw.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for RequestId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for RequestId {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Self::new(&raw).map_err(serde::de::Error::custom)
    }
}

/// Identifier of a service a client asks about. This is deliberately not a
/// systemd unit name: the helper maps it to whatever its policy allows, and
/// the client never points the helper at a unit, a path or a binary. Only
/// conservative characters are accepted, so it cannot smuggle path
/// separators or whitespace anywhere.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct ServiceId(String);

impl ServiceId {
    pub fn new(raw: &str) -> Result<Self, &'static str> {
        if raw.is_empty() {
            return Err("service id is empty");
        }
        if raw.chars().count() > MAX_SERVICE_ID_CHARS {
            return Err("service id is too long");
        }
        let valid = raw
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_' | '.'));
        if !valid {
            return Err("service id must match [a-z0-9._-]+");
        }
        Ok(Self(raw.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for ServiceId {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Self::new(&raw).map_err(serde::de::Error::custom)
    }
}

/// The closed set of operations. Each variant carries exactly the payload its
/// operation defines, so a request cannot ask one operation to act on another
/// operation's data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Operation {
    SystemPing,
    SystemInfo,
    NginxValidate,
    NginxReload,
    NginxRestart,
    ServiceStatus { service: ServiceId },
    ServiceRestart { service: ServiceId },
}

impl Operation {
    /// Wire name of the operation.
    pub fn name(&self) -> &'static str {
        match self {
            Self::SystemPing => "system.ping",
            Self::SystemInfo => "system.info",
            Self::NginxValidate => "nginx.validate",
            Self::NginxReload => "nginx.reload",
            Self::NginxRestart => "nginx.restart",
            Self::ServiceStatus { .. } => "service.status",
            Self::ServiceRestart { .. } => "service.restart",
        }
    }
}

/// One request: the protocol version, a correlation id and a typed operation
/// with its payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub version: u32,
    pub id: RequestId,
    pub operation: Operation,
}

impl Request {
    /// Parses one NDJSON line. Anything the protocol does not define is
    /// rejected with the error code the client deserves.
    pub fn parse(line: &[u8]) -> Result<Self, ProtocolError> {
        let raw: RawRequest = serde_json::from_slice(line).map_err(|error| ProtocolError {
            id: raw_id(line),
            code: ErrorCode::InvalidRequest,
            message: format!("request is not valid protocol json: {error}"),
        })?;

        let id = RequestId::new(&raw.id).map_err(|message| ProtocolError {
            id: None,
            code: ErrorCode::InvalidRequest,
            message: message.to_owned(),
        })?;

        if raw.version != PROTOCOL_VERSION {
            return Err(ProtocolError {
                code: ErrorCode::UnsupportedVersion,
                id: Some(id),
                message: format!(
                    "protocol version {} is not supported, this helper speaks {PROTOCOL_VERSION}",
                    raw.version
                ),
            });
        }

        let operation = match raw.operation.as_str() {
            "system.ping" => empty_payload(&raw.payload, &id).map(|()| Operation::SystemPing)?,
            "system.info" => empty_payload(&raw.payload, &id).map(|()| Operation::SystemInfo)?,
            "nginx.validate" => {
                empty_payload(&raw.payload, &id).map(|()| Operation::NginxValidate)?
            }
            "nginx.reload" => empty_payload(&raw.payload, &id).map(|()| Operation::NginxReload)?,
            "nginx.restart" => {
                empty_payload(&raw.payload, &id).map(|()| Operation::NginxRestart)?
            }
            "service.status" => service_payload(&raw.payload, &id)
                .map(|service| Operation::ServiceStatus { service })?,
            "service.restart" => service_payload(&raw.payload, &id)
                .map(|service| Operation::ServiceRestart { service })?,
            other => {
                return Err(ProtocolError {
                    code: ErrorCode::UnknownOperation,
                    id: Some(id),
                    message: format!("operation {other} is not defined"),
                });
            }
        };

        Ok(Self {
            version: raw.version,
            id,
            operation,
        })
    }
}

impl Serialize for Request {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        #[derive(Serialize)]
        struct RawRef<'a> {
            version: u32,
            id: &'a RequestId,
            operation: &'a str,
            payload: Value,
        }

        let payload = match &self.operation {
            Operation::SystemPing
            | Operation::SystemInfo
            | Operation::NginxValidate
            | Operation::NginxReload
            | Operation::NginxRestart => Value::Object(Default::default()),
            Operation::ServiceStatus { service } | Operation::ServiceRestart { service } => {
                serde_json::json!({ "service": service.as_str() })
            }
        };

        RawRef {
            version: self.version,
            id: &self.id,
            operation: self.operation.name(),
            payload,
        }
        .serialize(serializer)
    }
}

/// A request that did not survive validation. Carries the correlation id when
/// the envelope still had a usable one, so the client can match the error
/// response to its request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtocolError {
    pub id: Option<RequestId>,
    pub code: ErrorCode,
    pub message: String,
}

impl ProtocolError {
    /// Turns the failure into the response the client gets.
    pub fn into_response(self) -> Response {
        Response::error(
            self.id,
            ErrorObject {
                code: self.code,
                message: self.message,
            },
        )
    }
}

impl fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}: {}", self.code, self.message)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRequest {
    version: u32,
    id: String,
    operation: String,
    payload: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EmptyPayload {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ServicePayload {
    service: ServiceId,
}

fn empty_payload(payload: &Value, id: &RequestId) -> Result<(), ProtocolError> {
    serde_json::from_value::<EmptyPayload>(payload.clone())
        .map(|_| ())
        .map_err(|error| invalid_payload(id, error))
}

fn service_payload(payload: &Value, id: &RequestId) -> Result<ServiceId, ProtocolError> {
    let parsed: ServicePayload =
        serde_json::from_value(payload.clone()).map_err(|error| invalid_payload(id, error))?;
    Ok(parsed.service)
}

fn invalid_payload(id: &RequestId, error: serde_json::Error) -> ProtocolError {
    ProtocolError {
        id: Some(id.clone()),
        code: ErrorCode::InvalidPayload,
        message: format!("payload does not match the operation: {error}"),
    }
}

/// Best-effort correlation id of a request that failed to parse, used for the
/// error response. Anything unusable becomes `None`.
fn raw_id(line: &[u8]) -> Option<RequestId> {
    let value: Value = serde_json::from_slice(line).ok()?;
    let id = value.get("id")?.as_str()?;
    RequestId::new(id).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(json: &str) -> Result<Request, ProtocolError> {
        Request::parse(json.as_bytes())
    }

    #[test]
    fn parses_documented_ping_request() {
        let request =
            parse(r#"{"version":1,"id":"req-001","operation":"system.ping","payload":{}}"#)
                .expect("valid request");
        assert_eq!(request.version, 1);
        assert_eq!(request.id.as_str(), "req-001");
        assert_eq!(request.operation, Operation::SystemPing);
    }

    #[test]
    fn serializes_documented_request_shape() {
        let request = Request {
            version: PROTOCOL_VERSION,
            id: RequestId::new("req-002").expect("id"),
            operation: Operation::ServiceRestart {
                service: ServiceId::new("nginx").expect("service"),
            },
        };

        let encoded = serde_json::to_string(&request).expect("serialize");
        assert_eq!(
            encoded,
            r#"{"version":1,"id":"req-002","operation":"service.restart","payload":{"service":"nginx"}}"#
        );
    }

    #[test]
    fn roundtrips_every_operation() {
        let operations = [
            Operation::SystemPing,
            Operation::SystemInfo,
            Operation::NginxValidate,
            Operation::NginxReload,
            Operation::NginxRestart,
            Operation::ServiceStatus {
                service: ServiceId::new("nginx").expect("service"),
            },
            Operation::ServiceRestart {
                service: ServiceId::new("docker").expect("service"),
            },
        ];

        for operation in operations {
            let request = Request {
                version: PROTOCOL_VERSION,
                id: RequestId::new("roundtrip").expect("id"),
                operation: operation.clone(),
            };
            let encoded = serde_json::to_string(&request).expect("serialize");
            let decoded = parse(&encoded).expect("parse back");
            assert_eq!(decoded.operation, operation);
        }
    }

    #[test]
    fn rejects_unsupported_version() {
        let error =
            parse(r#"{"version":2,"id":"req-1","operation":"system.ping","payload":{}}"#)
                .expect_err("version 2 is not spoken");
        assert_eq!(error.code, ErrorCode::UnsupportedVersion);
        assert_eq!(error.id.map(|id| id.as_str().to_owned()), Some("req-1".into()));
    }

    #[test]
    fn rejects_unknown_operation() {
        let error =
            parse(r#"{"version":1,"id":"req-1","operation":"system.exec","payload":{}}"#)
                .expect_err("operation does not exist");
        assert_eq!(error.code, ErrorCode::UnknownOperation);
    }

    #[test]
    fn rejects_unknown_fields_in_envelope() {
        let error = parse(
            r#"{"version":1,"id":"req-1","operation":"system.ping","payload":{},"extra":true}"#,
        )
        .expect_err("no fields beyond the protocol");
        assert_eq!(error.code, ErrorCode::InvalidRequest);
    }

    #[test]
    fn rejects_unknown_fields_in_payload() {
        let error = parse(
            r#"{"version":1,"id":"req-1","operation":"system.ping","payload":{"cmd":"ls"}}"#,
        )
        .expect_err("payload is exactly the documented one");
        assert_eq!(error.code, ErrorCode::InvalidPayload);
    }

    #[test]
    fn rejects_payload_of_another_operation() {
        let error = parse(
            r#"{"version":1,"id":"req-1","operation":"service.restart","payload":{"unit":"nginx"}}"#,
        )
        .expect_err("service is the only accepted key");
        assert_eq!(error.code, ErrorCode::InvalidPayload);
    }

    #[test]
    fn rejects_service_id_with_path_syntax() {
        let error = parse(
            r#"{"version":1,"id":"req-1","operation":"service.restart","payload":{"service":"../etc/passwd"}}"#,
        )
        .expect_err("path separators are not an identifier");
        assert_eq!(error.code, ErrorCode::InvalidPayload);
    }

    #[test]
    fn rejects_broken_json_without_id() {
        let error = parse("this is not json").expect_err("garbage");
        assert_eq!(error.code, ErrorCode::InvalidRequest);
        assert_eq!(error.id, None);
    }

    #[test]
    fn keeps_id_of_broken_payload() {
        let error = parse(
            r#"{"version":1,"id":"req-9","operation":"service.restart","payload":3}"#,
        )
        .expect_err("payload must be an object");
        assert_eq!(error.id.map(|id| id.as_str().to_owned()), Some("req-9".into()));
    }

    #[test]
    fn rejects_control_characters_in_id() {
        let error = parse("{\"version\":1,\"id\":\"a\\nb\",\"operation\":\"system.ping\",\"payload\":{}}")
            .expect_err("newline in id");
        assert_eq!(error.code, ErrorCode::InvalidRequest);
    }
}
