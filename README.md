# heimdall

Homelab manager.

Documentation lives in [`docs/`](docs/README.md): see
[backend](docs/backend.md) and [frontend](docs/frontend.md).

## Stack

- Backend: Rust, axum. Serves the API and the built frontend from a single binary.
- Frontend: TypeScript, React, Vite, shadcn/ui.

## Layout

- `crates/heimdall`: binary crate, the composition root. Binds the socket and runs
  every subsystem in one process.
- `crates/server`: HTTP subsystem as a library crate. Embeds `frontend/dist` into
  the binary at compile time.
- `crates/heimdall-protocol`: wire protocol shared by both binaries: message
  types, the closed operation set and the NDJSON codec.
- `crates/heimdall-privileged`: separate binary that runs privileged operations on
  behalf of the main process. Builds independently from `heimdall`.
- `frontend`: React application.

## Configuration

| Variable | Default | Description        |
| -------- | ------- | ------------------ |
| `PORT`   | `3000`  | HTTP listen port.  |

## Development

Build the frontend first, then the server:

```bash
cd frontend
bun install
bun run build
cd ..
cargo run -p heimdall
```

The frontend must be built before compiling the server, because the build output
is embedded into the binary.

For frontend hot reload run `bun run dev` in `frontend/` separately.

## Adding a subsystem

Each subsystem is a library crate under `crates/` with a `run`-style async entry
point that takes a `CancellationToken` and returns when it is cancelled. Add the
crate to `members` in the workspace `Cargo.toml`, add it as a path dependency of
`heimdall`, and spawn it in `crates/heimdall/src/main.rs`.

## Process model

All subsystems run in one binary under a `JoinSet`. If any subsystem task exits,
the process logs it, cancels the token and exits with code 1, so the supervisor
(systemd, Docker) restarts the whole unit. SIGTERM and Ctrl+C trigger a graceful
shutdown: the token is cancelled, each subsystem drains its work and the process
exits with code 0.

## Privileged binary

`heimdall-privileged` is a standalone binary, not a subsystem of the main
process: it has its own entry point, is not linked into `heimdall` and is built
separately with `cargo run -p heimdall-privileged`. It runs as root, the main
process runs as the unprivileged `heimdall` user.

The socket path (`/run/heimdall/privileged.sock`) and the client login name
(`heimdall`) are compiled in, not read from the environment: a privileged binary
must not let its listen path or its trust anchor be steered at runtime. On
startup it creates `/run/heimdall/` if needed, removes a stale socket file left
by an earlier run and binds the socket with owner-only permissions. If the
client user cannot be resolved at startup, the process exits and serves nobody.

### Client authorization

Every connection is authenticated through `SO_PEERCRED`, so the kernel reports
the peer uid and pid and the client cannot forge them the way it could forge
anything sent over the socket. A peer whose uid is not the `heimdall` user is
logged and dropped at once, as is a connection whose credentials cannot be
read. Nothing else about a request is trusted.

### Wire protocol

Both binaries speak the protocol defined in `crates/heimdall-protocol`:
NDJSON over the unix socket, UTF-8, one JSON document per line, one request
answered by one response on the same connection.

A request:

```json
{"version":1,"id":"req-001","operation":"system.ping","payload":{}}
```

A successful response:

```json
{"version":1,"id":"req-001","status":"success","data":{"pong":true},"error":null}
```

A failed response, here for an unknown operation:

```json
{"version":1,"id":"req-001","status":"error","data":null,"error":{"code":"UNKNOWN_OPERATION","message":"operation system.exec is not defined"}}
```

The `id` is echoed from the request so the client can match responses to
requests. It is `null` only when the request broke before an id could be read.

Operations of protocol version 1:

| Operation        | Payload               | Behavior                                     |
| ---------------- | --------------------- | -------------------------------------------- |
| `system.ping`    | `{}`                  | Answers `{"pong":true}`.                     |
| `system.info`    | `{}`                  | Protocol version, helper version, uptime.    |
| `nginx.validate` | `{}`                  | Answers `UNSUPPORTED_OPERATION` for now.      |
| `nginx.reload`   | `{}`                  | Answers `UNSUPPORTED_OPERATION` for now.      |
| `nginx.restart`  | `{}`                  | Answers `UNSUPPORTED_OPERATION` for now.      |
| `service.status` | `{"service":"nginx"}` | Answers `UNSUPPORTED_OPERATION` for now.      |
| `service.restart`| `{"service":"nginx"}` | Answers `UNSUPPORTED_OPERATION` for now.      |

The operations that touch nginx or systemd stay unimplemented until the access
policy exists that says which services and configuration paths each of them may
touch. The helper alone will decide what an operation acts on: no message names
a command, a path or an executable, and `service` is an identifier the helper
maps to units itself, never a unit name supplied by the client.

The transport is strict on purpose:

- Unknown fields anywhere in a message are rejected.
- Unknown operations are rejected.
- A payload that does not match its operation is rejected.
- A request id must be printable and short; a service identifier must match
  `[a-z0-9._-]+`.
- A message over 1 MiB is refused with `PAYLOAD_TOO_LARGE` and the connection
  is closed, as it is after any framing error.
- A request left unanswered for 30 seconds closes the connection, and at most
  8 connections are served at once.

Error codes are a closed set: `INVALID_REQUEST`, `UNKNOWN_OPERATION`,
`INVALID_PAYLOAD`, `UNSUPPORTED_VERSION`, `UNSUPPORTED_OPERATION`,
`PAYLOAD_TOO_LARGE`, `INTERNAL_ERROR`.

## API

- `GET /api/health` returns `{"status":"ok"}`.
- Everything else serves the frontend, falling back to `index.html` for client-side routes.
