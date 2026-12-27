# Privileged control protocol

Protocol version 1. It is spoken over the control socket between the main
heimdall process and `heimdall-privileged`. The format is defined in
`crates/heimdall-protocol`, which both binaries use, so the wire format has
exactly one definition.

## Transport

Unix domain socket, `SOCK_STREAM`. Messages are UTF-8 NDJSON: one JSON
document per line, terminated by `\n`. One request is answered by one response
on the same connection, in order. A connection carries as many
request/response pairs as the client needs.

## Request

```json
{"version":1,"id":"req-001","operation":"system.ping","payload":{}}
```

| Field     | Type   | Meaning                                                       |
| --------- | ------ | ------------------------------------------------------------- |
| `version` | number | Protocol version. Must be `1`.                                |
| `id`      | string | Correlation id chosen by the client, echoed in the response.  |
| `operation` | string | One operation from the closed set below.                   |
| `payload` | object | Operation payload, exactly the fields of that operation.      |

An id must be printable and at most 128 characters. Fields outside this table
are rejected.

## Response

A success carries data and no error:

```json
{"version":1,"id":"req-001","status":"success","data":{"pong":true},"error":null}
```

A failure carries a structured error and no data:

```json
{"version":1,"id":"req-001","status":"error","data":null,"error":{"code":"INVALID_PAYLOAD","message":"payload does not match the operation: ..."}}
```

| Field     | Type          | Meaning                                                     |
| --------- | ------------- | ----------------------------------------------------------- |
| `version` | number        | Protocol version spoken by the helper.                     |
| `id`      | string, null  | The request id. `null` when the request broke before an id  |
|           |               | could be read.                                              |
| `status`  | string        | `success` or `error`.                                       |
| `data`    | object, null  | Result data on success, `null` on error.                    |
| `error`   | object, null  | `{"code": ..., "message": ...}` on error, `null` on success. |

## Operations

The operation set is closed. An operation name outside this table answers
`UNKNOWN_OPERATION`.

| Operation         | Payload                 | Behavior                                   |
| ----------------- | ----------------------- | ------------------------------------------ |
| `system.ping`     | `{}`                    | Answers `{"pong":true}`.                   |
| `system.info`     | `{}`                    | Answers protocol version, helper version   |
|                   |                         | and uptime in seconds.                     |
| `nginx.validate`  | `{}`                    | Answers `UNSUPPORTED_OPERATION` for now.   |
| `nginx.reload`    | `{}`                    | Answers `UNSUPPORTED_OPERATION` for now.   |
| `nginx.restart`   | `{}`                    | Answers `UNSUPPORTED_OPERATION` for now.   |
| `service.status`  | `{"service":"<id>"}`    | Answers `UNSUPPORTED_OPERATION` for now.   |
| `service.restart` | `{"service":"<id>"}`    | Answers `UNSUPPORTED_OPERATION` for now.   |

The service identifier is not a systemd unit name. It must match `[a-z0-9._-]+`
and be at most 64 characters; the helper maps it to whatever its access policy
allows. The nginx and service operations stay unimplemented until that policy
exists, because the helper alone decides what an operation touches.

## Error codes

The code set is closed, so a client can branch on it without parsing prose.

| Code                   | Meaning                                                  |
| ---------------------- | -------------------------------------------------------- |
| `INVALID_REQUEST`      | The message does not fit the request shape.              |
| `UNKNOWN_OPERATION`    | The operation is not in the set above.                   |
| `INVALID_PAYLOAD`      | The payload does not match its operation.                |
| `UNSUPPORTED_VERSION`  | The request speaks a version the helper does not.        |
| `UNSUPPORTED_OPERATION`| The operation exists but is not implemented yet.        |
| `PAYLOAD_TOO_LARGE`    | The message exceeds 1 MiB.                               |
| `INTERNAL_ERROR`       | The helper failed internally.                            |

## Limits and strictness

- A message is at most 1 MiB, excluding the terminating newline. A longer one
  is answered with `PAYLOAD_TOO_LARGE` and the connection is closed.
- Any framing error closes the connection: a message that cannot be delimited
  leaves the stream position undefined.
- Unknown fields anywhere in a message are rejected, at the envelope and inside
  the payload.
- A request that is not answered within 30 seconds closes the connection.
- At most 8 connections are served at once; further accepts are dropped.

## Versioning

A request with any `version` other than `1` answers `UNSUPPORTED_VERSION`.
Version 1 is strictly one request, one response. Long running operations that
return a result later would arrive in a later version without changing the
transport.
