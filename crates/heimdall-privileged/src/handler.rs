use std::time::Instant;

use heimdall_protocol::{
    ErrorCode, ErrorObject, InfoData, Operation, PongData, Request, Response, PROTOCOL_VERSION,
};

/// Runs one parsed request and builds its response.
///
/// Only the self-contained `system` operations are served. Everything else
/// answers `UnsupportedOperation` until the access policy exists that decides
/// which services and configuration paths each operation may touch: an
/// operation the helper does not fully constrain must not run.
pub fn handle(request: &Request, started: Instant) -> Response {
    let id = request.id.clone();

    let data = match &request.operation {
        Operation::SystemPing => serde_json::to_value(PongData { pong: true }),
        Operation::SystemInfo => serde_json::to_value(InfoData {
            protocol_version: PROTOCOL_VERSION,
            version: env!("CARGO_PKG_VERSION").to_owned(),
            uptime_seconds: started.elapsed().as_secs(),
        }),
        Operation::NginxValidate
        | Operation::NginxReload
        | Operation::NginxRestart
        | Operation::ServiceStatus { .. }
        | Operation::ServiceRestart { .. } => {
            return Response::error(
                Some(id),
                ErrorObject {
                    code: ErrorCode::UnsupportedOperation,
                    message: format!(
                        "operation {} is not implemented yet",
                        request.operation.name()
                    ),
                },
            );
        }
    };

    match data {
        Ok(data) => Response::success(id, data),
        Err(error) => Response::error(
            Some(id),
            ErrorObject {
                code: ErrorCode::InternalError,
                message: format!("response data does not serialize: {error}"),
            },
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heimdall_protocol::{Request, ServiceId};

    fn request(operation: Operation) -> Request {
        Request {
            version: PROTOCOL_VERSION,
            id: heimdall_protocol::RequestId::new("req-1").expect("id"),
            operation,
        }
    }

    #[test]
    fn answers_ping_with_pong() {
        let response = handle(&request(Operation::SystemPing), Instant::now());

        assert_eq!(response.status, heimdall_protocol::ResponseStatus::Success);
        assert_eq!(response.data, Some(serde_json::json!({"pong": true})));
        assert!(response.validate().is_ok());
    }

    #[test]
    fn answers_info_with_protocol_version() {
        let response = handle(&request(Operation::SystemInfo), Instant::now());

        let data: InfoData =
            serde_json::from_value(response.data.expect("data")).expect("info data");
        assert_eq!(data.protocol_version, PROTOCOL_VERSION);
        assert!(data.version.is_empty() == false);
    }

    #[test]
    fn refuses_nginx_operations_until_policy_exists() {
        for operation in [
            Operation::NginxValidate,
            Operation::NginxReload,
            Operation::NginxRestart,
        ] {
            let response = handle(&request(operation), Instant::now());
            assert_eq!(
                response.error.expect("error").code,
                ErrorCode::UnsupportedOperation
            );
        }
    }

    #[test]
    fn refuses_service_operations_until_policy_exists() {
        let service = ServiceId::new("nginx").expect("service");
        for operation in [
            Operation::ServiceStatus {
                service: service.clone(),
            },
            Operation::ServiceRestart {
                service: service.clone(),
            },
        ] {
            let response = handle(&request(operation), Instant::now());
            assert_eq!(
                response.error.expect("error").code,
                ErrorCode::UnsupportedOperation
            );
        }
    }
}
