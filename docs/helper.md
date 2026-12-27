# heimdall-privileged

`heimdall-privileged` is a standalone binary that runs privileged operations on
behalf of the main heimdall process: validating nginx configuration, applying
it, reloading or restarting nginx, restarting allowed services and reporting
service status. The main process stays unprivileged; every action that needs
root goes through this helper over a unix socket.

The helper is not a subsystem of the main binary. It has its own entry point,
is not linked into `heimdall` and builds separately:

```bash
cargo build --release -p heimdall-privileged
```

## Process model

The helper runs as root. The main heimdall process runs as the `heimdall` user
and connects to the control socket as a client. Each process has its own
lifecycle, so a crash of one does not take the other down.

The socket path (`/run/heimdall/privileged.sock`) and the client login name
(`heimdall`) are compiled into the binary. They are deliberately not read from
the environment: a privileged binary must not let its listen path or its trust
anchor be steered at runtime.

## Security model

- Client identity comes from the kernel. Every connection is checked through
  `SO_PEERCRED`, which reports the peer uid and pid of the connecting process.
  The client cannot forge these values the way it could forge anything sent
  over the socket.
- Only the `heimdall` uid is served. A connection from any other uid is logged
  and dropped at once, as is a connection whose credentials cannot be read.
- The socket is owned by `root` and group-owned by the `heimdall` user with
  `0660`, so the unprivileged main process can connect while other system users
  cannot. File access and process identity are checked separately: the
  `SO_PEERCRED` uid check still runs on every connection. At startup a stale
  socket file left by an earlier run is removed; a path that exists and is not
  a socket is refused.
- Fail closed. If the `heimdall` user cannot be resolved at startup, the process
  exits and serves nobody.
- No message can ask the helper to run an arbitrary command. The protocol has a
  closed operation set, no field names a command, a path or an executable, and
  service identifiers are mapped to systemd units by the helper itself, never
  taken from the client as unit names. See [protocol.md](protocol.md).
- Resource limits: 1 MiB per message, 30 seconds per request, 8 connections at
  once.

## Working with the helper

Run it as root. It logs to stderr through `tracing`:

```bash
sudo ./target/release/heimdall-privileged
```

A client must run as the `heimdall` user; anyone else is dropped on connect.
Any unix stream client that speaks the NDJSON protocol works. With `socat`:

```bash
printf '%s\n' '{"version":1,"id":"req-001","operation":"system.ping","payload":{}}' \
  | sudo -u heimdall socat - UNIX-CONNECT:/run/heimdall/privileged.sock
```

Every request line gets exactly one response line back:

```json
{"version":1,"id":"req-001","status":"success","data":{"pong":true},"error":null}
```

On SIGTERM or Ctrl+C the helper stops accepting, removes the socket file and
exits with code 0. A startup failure, such as a missing `heimdall` user or an
occupied socket path, exits with code 1 after logging the reason.

## What is implemented

`system.ping` and `system.info` are served. The nginx and service operations
answer `UNSUPPORTED_OPERATION` until the access policy exists that decides
which services and configuration paths each of them may touch. The systemd unit
file is not part of this repository yet; run the helper directly for now.
