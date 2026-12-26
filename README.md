# heimdall

Homelab manager.

## Stack

- Backend: Rust, axum. Serves the API and the built frontend from a single binary.
- Frontend: TypeScript, React, Vite, shadcn/ui.

## Layout

- `crates/server`: HTTP server. Embeds `frontend/dist` into the binary at compile time.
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
cargo run -p heimdall-server
```

The frontend must be built before compiling the server, because the build output
is embedded into the binary.

For frontend hot reload run `bun run dev` in `frontend/` separately.

## API

- `GET /api/health` returns `{"status":"ok"}`.
- Everything else serves the frontend, falling back to `index.html` for client-side routes.
