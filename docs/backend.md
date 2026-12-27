# Backend

Rust workspace that produces one binary running every subsystem in one process.

## Crates

`crates/heimdall` is the binary crate and the composition root. It reads
configuration, binds the HTTP socket and starts each subsystem inside a
`JoinSet`. `crates/server` is the HTTP subsystem exposed as a library crate: it
owns the axum router, the API routes and the embedded frontend.

A future subsystem such as `homelab-bot` is a library crate under `crates/` with
an async entry point. Add it to `members` in the workspace `Cargo.toml`, add it
as a path dependency of `heimdall`, and spawn it from `crates/heimdall/src/main.rs`.

## Process model

All subsystems run under one `JoinSet` sharing one `CancellationToken`:

- If any subsystem task exits, the process logs the result, cancels the token
  and exits with code 1. systemd or Docker restarts the whole unit.
- SIGTERM and Ctrl+C cancel the token. Each subsystem drains its work, the
  process waits for every task and exits with code 0.

The HTTP subsystem reacts to the token through `with_graceful_shutdown`, so
in-flight requests finish before the listener closes.

## Configuration

| Variable | Default | Description       |
| -------- | ------- | ----------------- |
| `PORT`   | `3000`  | HTTP listen port. |

`PORT` is read once at startup by `crates/heimdall/src/config.rs`. An unset or
unparsable value falls back to the default.

## HTTP subsystem

Routes live in `crates/server/src/routes.rs`:

- `GET /api/health` returns `{"status":"ok"}`.
- Every other path serves the embedded frontend, falling back to `index.html`
  so client-side routes survive a hard refresh.

Static assets are compiled into the binary with `rust-embed` from
`frontend/dist`. The build therefore requires a frontend build first, and a
rebuild is needed whenever `frontend/dist` changes.

## Tests and checks

- `cargo test` covers the configuration fallback.
- `cargo build` must be clean of warnings.
- Smoke test: start the binary, hit `/api/health`, send SIGTERM, expect exit
  code 0.