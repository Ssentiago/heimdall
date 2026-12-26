# heimdall

Homelab manager.

## Stack

- Backend: Rust, axum. Serves the API and the built frontend from a single binary.
- Frontend: TypeScript, React, Vite, shadcn/ui.

## Layout

- `crates/heimdall`: binary crate, the composition root. Binds the socket and runs
  every subsystem in one process.
- `crates/server`: HTTP subsystem as a library crate. Embeds `frontend/dist` into
  the binary at compile time.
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

## API

- `GET /api/health` returns `{"status":"ok"}`.
- Everything else serves the frontend, falling back to `index.html` for client-side routes.
