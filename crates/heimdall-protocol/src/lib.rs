//! Wire protocol between the main heimdall process and `heimdall-privileged`.
//!
//! Transport: a unix domain socket carrying UTF-8 NDJSON. One JSON document
//! per line, terminated by `\n`, one request answered by one response on the
//! same connection. A request names its operation and carries a payload that
//! matches that operation and nothing else.
//!
//! The operation set is closed. Nothing in a message may name a command, a
//! path or an executable: the helper alone decides what an operation touches.
//! Both binaries speak through this crate, so the wire format has exactly one
//! definition.

mod codec;
mod request;
mod response;

pub use codec::{read_message, write_message, CodecError, MAX_MESSAGE_BYTES};
pub use request::{Operation, ProtocolError, Request, RequestId, ServiceId};
pub use response::{ErrorCode, ErrorObject, InfoData, PongData, Response, ResponseStatus};

/// Wire protocol version this crate speaks. A request with any other version
/// is answered with `UnsupportedVersion`.
pub const PROTOCOL_VERSION: u32 = 1;
