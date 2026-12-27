# Documentation

Heimdall is a homelab manager. This folder describes how the codebase is
organized. Start here, then read the subsystem pages.

## Contents

- [Backend](backend.md): Rust workspace, the composition root, the HTTP
  subsystem, configuration and the process model.
- [Frontend](frontend.md): React application, its build output and how it ends
  up inside the server binary.
- [Installation](install.md): `install.sh`, the release asset contract, the
  installed layout, updates and uninstalling.

## At a glance

The repository holds one Rust workspace and one frontend package:

| Path       | What it is                                                       |
| ---------- | ---------------------------------------------------------------- |
| `crates/heimdall` | Binary crate. Composition root: binds the socket, runs subsystems, handles signals. |
| `crates/server`   | HTTP subsystem as a library crate. Serves the API and the built frontend. |
| `frontend`        | React + TypeScript application, built with Vite.                 |

One binary runs everything. Subsystems are library crates joined through the
composition root, so `homelab-bot` and future parts plug in the same way.

## Working rules

Build the frontend before the server. The server embeds `frontend/dist` at
compile time, so a stale `dist` produces a stale binary.

```bash
cd frontend && bun install && bun run build && cd ..
cargo build
```

Run the app with `cargo run -p heimdall`. Configuration is described in the
backend page.