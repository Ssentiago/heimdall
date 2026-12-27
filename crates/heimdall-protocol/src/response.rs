use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::request::RequestId;
use crate::PROTOCOL_VERSION;

/// Machine-readable failure reason. Closed set: a client must be able to
/// branch on the code without parsing prose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode {
    /// The message does not fit the request or response shape.
    InvalidRequest,
    /// The request names an operation the protocol does not define.
    UnknownOperation,
    /// The payload does not match the operation it accompanies.
    InvalidPayload,
    /// The request speaks a protocol version the helper does not.
    UnsupportedVersion,
    /// The operation exists but the helper does not implement it yet.
    UnsupportedOperation,
    /// The message exceeds `MAX_MESSAGE_BYTES`.
    PayloadTooLarge,
    /// The helper failed internally and says nothing more on purpose.
    InternalError,
}

/// Structured error carried by a failed response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ErrorObject {
    pub code: ErrorCode,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResponseStatus {
    Success,
    Error,
}

/// One response. `data` is set on success, `error` on failure; the
/// constructors maintain that invariant and `validate` re-checks it on the
/// receiving side. `id` is the request id, or `None` when the request broke
/// before an id could be read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Response {
    pub version: u32,
    pub id: Option<RequestId>,
    pub status: ResponseStatus,
    pub data: Option<Value>,
    pub error: Option<ErrorObject>,
}

impl Response {
    pub fn success(id: RequestId, data: Value) -> Self {
        Self {
            version: PROTOCOL_VERSION,
            id: Some(id),
            status: ResponseStatus::Success,
            data: Some(data),
            error: None,
        }
    }

    pub fn error(id: Option<RequestId>, error: ErrorObject) -> Self {
        Self {
            version: PROTOCOL_VERSION,
            id,
            status: ResponseStatus::Error,
            data: None,
            error: Some(error),
        }
    }

    /// Enforces the success/error invariant on a response that came off the
    /// wire.
    pub fn validate(&self) -> Result<(), &'static str> {
        match self.status {
            ResponseStatus::Success if self.error.is_some() => {
                Err("success response carries an error")
            }
            ResponseStatus::Success if self.data.is_none() => {
                Err("success response carries no data")
            }
            ResponseStatus::Error if self.error.is_none() => {
                Err("error response carries no error object")
            }
            ResponseStatus::Error if self.data.is_some() => {
                Err("error response carries data")
            }
            _ => Ok(()),
        }
    }
}

/// Data of `system.ping`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PongData {
    pub pong: bool,
}

/// Data of `system.info`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InfoData {
    pub protocol_version: u32,
    pub version: String,
    pub uptime_seconds: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_documented_error_shape() {
        let response = Response::error(
            Some(RequestId::new("req-001").expect("id")),
            ErrorObject {
                code: ErrorCode::InvalidPayload,
                message: String::from("Configuration test failed"),
            },
        );

        let encoded = serde_json::to_string(&response).expect("serialize");
        assert_eq!(
            encoded,
            r#"{"version":1,"id":"req-001","status":"error","data":null,"error":{"code":"INVALID_PAYLOAD","message":"Configuration test failed"}}"#
        );
    }

    #[test]
    fn serializes_documented_success_shape() {
        let response = Response::success(
            RequestId::new("req-001").expect("id"),
            serde_json::to_value(PongData { pong: true }).expect("data"),
        );

        let encoded = serde_json::to_string(&response).expect("serialize");
        assert_eq!(
            encoded,
            r#"{"version":1,"id":"req-001","status":"success","data":{"pong":true},"error":null}"#
        );
    }

    #[test]
    fn error_response_has_null_id_when_envelope_broke() {
        let response = Response::error(
            None,
            ErrorObject {
                code: ErrorCode::InvalidRequest,
                message: String::from("request is not valid protocol json"),
            },
        );

        let encoded = serde_json::to_string(&response).expect("serialize");
        assert!(encoded.contains(r#""id":null"#));
    }

    #[test]
    fn constructed_responses_validate() {
        let success = Response::success(
            RequestId::new("req-1").expect("id"),
            serde_json::json!({ "pong": true }),
        );
        assert!(success.validate().is_ok());

        let failure = Response::error(
            Some(RequestId::new("req-1").expect("id")),
            ErrorObject {
                code: ErrorCode::InternalError,
                message: String::from("boom"),
            },
        );
        assert!(failure.validate().is_ok());
    }

    #[test]
    fn rejects_inconsistent_response() {
        let mut response = Response::success(
            RequestId::new("req-1").expect("id"),
            serde_json::json!({ "pong": true }),
        );
        response.error = Some(ErrorObject {
            code: ErrorCode::InternalError,
            message: String::from("boom"),
        });
        assert!(response.validate().is_err());
    }
}
