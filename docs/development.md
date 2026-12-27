# Development

## Stack

- Backend: Rust, axum. Serves the API and the built frontend from a single
  binary.
- Frontend: TypeScript, React, Vite, shadcn/ui.

## Layout

- `crates/heimdall`: binary crate, the composition root. Binds the socket and
  runs every subsystem in one process.
- `crates/server`: HTTP subsystem as a library crate. Embeds `frontend/dist`
  into the binary at compile time.
- `crates/heimdall-protocol`: wire protocol shared by both binaries: message
  types, the closed operation set and the NDJSON codec.
- `crates/heimdall-privileged`: separate binary that runs privileged operations
  on behalf of the main process. Builds independently from `heimdall`.
- `frontend`: React application.
- `docs`: protocol and helper documentation.

## Configuration

| Variable | Default | Description        |
| -------- | ------- | ------------------ |
| `PORT`   | `3000`  | HTTP listen port.  |

The privileged helper takes no configuration: its socket path and client user
are compiled in on purpose, see [helper.md](helper.md).

## Building and running

Build the frontend first, then the server:

```bash
cd frontend
bun install
bun run build
cd ..
cargo run -p heimdall
```

The frontend must be built before compiling the server, because the build
output is embedded into the binary.

For frontend hot reload run `bun run dev` in `frontend/` separately.

The privileged helper builds and runs on its own, as root:

```bash
cargo build --release -p heimdall-privileged
sudo ./target/release/heimdall-privileged
```

## Process model

All subsystems of the main binary run in one process under a `JoinSet`. If any
subsystem task exits, the process logs it, cancels the token and exits with
code 1, so the supervisor (systemd, Docker) restarts the whole unit. SIGTERM
and Ctrl+C trigger a graceful shutdown: the token is cancelled, each subsystem
drains its work and the process exits with code 0.

`heimdall-privileged` is a separate process with its own lifecycle and
shutdown handling, see [helper.md](helper.md).

## Adding a subsystem

Each subsystem is a library crate under `crates/` with a `run`-style async
entry point that takes a `CancellationToken` and returns when it is cancelled.
Add the crate to `members` in the workspace `Cargo.toml`, add it as a path
dependency of `heimdall`, and spawn it in `crates/heimdall/src/main.rs`.

## Adding a protocol operation

The operation set is closed on purpose, so every addition is deliberate:

1. Add a variant to `Operation` in `crates/heimdall-protocol/src/request.rs`
   with its wire name and payload, and extend the parser and the serializer
   around it. Reject anything beyond the documented payload.
2. Add the operation's response data type in
   `crates/heimdall-protocol/src/response.rs` when it returns structured data.
3. Handle the operation in `crates/heimdall-privileged/src/handler.rs`. An
   operation that touches services or configuration files needs an access
   policy check before it runs anything.
4. Update the table in [protocol.md](protocol.md) and the tests in both crates.
