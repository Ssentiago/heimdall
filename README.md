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
read. Nothing else about a request is trusted. The protocol between the two
binaries is not defined yet: an authorized connection is accepted and held open
until the client closes it. This is a bootstrap only.

## API

- `GET /api/health` returns `{"status":"ok"}`.
- Everything else serves the frontend, falling back to `index.html` for client-side routes.
