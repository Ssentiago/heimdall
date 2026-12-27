# heimdall

Homelab manager.

Serves its web interface and API from a single backend binary. Privileged
operations, such as managing nginx and system services, run in a separate
root helper so the main process stays unprivileged.

## Stack

- Backend: Rust, axum, single binary with the frontend embedded.
- Frontend: TypeScript, React, Vite, shadcn/ui.

## Running from source

Build the frontend first, then the server:

```bash
cd frontend
bun install
bun run build
cd ..
cargo run -p heimdall
```

For frontend hot reload run `bun run dev` in `frontend/` separately.

## Configuration

| Variable | Default | Description        |
| -------- | ------- | ------------------ |
| `PORT`   | `3000`  | HTTP listen port.  |

## API

- `GET /api/health` returns `{"status":"ok"}`.
- Everything else serves the frontend, falling back to `index.html` for
  client-side routes.

## Documentation

- [docs/helper.md](docs/helper.md): the privileged helper: what it does, its
  security model and how to work with it.
- [docs/protocol.md](docs/protocol.md): the control protocol between the two
  binaries.
- [docs/development.md](docs/development.md): workspace layout, process model
  and how to extend the code.

## License

GPL-3.0, see [LICENSE](LICENSE).
