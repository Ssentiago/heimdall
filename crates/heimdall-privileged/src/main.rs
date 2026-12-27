mod handler;
mod peer;

use std::fs;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{chown, FileTypeExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use heimdall_protocol::{
    read_message, write_message, CodecError, ErrorCode, ErrorObject, Request, Response,
    MAX_MESSAGE_BYTES,
};
use tokio::io::{AsyncWrite, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

#[cfg(not(target_os = "linux"))]
compile_error!("heimdall-privileged runs on Linux only");

/// The only socket the helper serves on. Fixed at compile time: a privileged
/// binary must not take its listen path from the environment, or whoever
/// controls the environment controls where the root-owned socket appears.
const SOCKET_PATH: &str = "/run/heimdall/privileged.sock";

/// The only client identity the helper accepts, fixed for the same reason as
/// `SOCKET_PATH`: the trust anchor of the whole authorization check must not
/// be steerable at runtime.
const CLIENT_USER: &str = "heimdall";

/// How long a client may leave a request unanswered before the connection is
/// closed.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// How many connections the helper serves at once. Beyond this, accepts are
/// dropped: a bounded helper cannot be run out of file descriptors by its own
/// client.
const MAX_CONNECTIONS: usize = 8;

/// Composition root of the privileged binary. Listens on a unix socket for
/// the main heimdall process and runs privileged operations on its behalf,
/// speaking the NDJSON protocol of `heimdall-protocol`.
#[tokio::main]
async fn main() {
    tracing_subscriber::fmt::init();

    let client = match peer::resolve_user(CLIENT_USER) {
        Ok(ids) => ids,
        Err(error) => {
            tracing::error!(
                %error,
                user = CLIENT_USER,
                "client user cannot be resolved, refusing to serve anyone"
            );
            std::process::exit(1);
        }
    };
    tracing::info!(
        user = CLIENT_USER,
        client_uid = client.uid,
        client_gid = client.gid,
        "client identity resolved"
    );

    let token = CancellationToken::new();

    let watcher = tokio::spawn({
        let token = token.clone();
        async move {
            shutdown_signal().await;
            tracing::info!("shutdown signal received");
            token.cancel();
        }
    });

    if let Err(error) = run(
        PathBuf::from(SOCKET_PATH),
        client.uid,
        client.gid,
        token.clone(),
    )
    .await
    {
        tracing::error!(%error, "privileged listener failed");
        std::process::exit(1);
    }

    let _ = watcher.await;
}

/// Binds the control socket and serves until the token is cancelled, then
/// removes the socket file and returns.
async fn run(
    socket_path: PathBuf,
    client_uid: u32,
    client_gid: u32,
    token: CancellationToken,
) -> io::Result<()> {
    let listener = bind(&socket_path)?;
    restrict_socket(&socket_path, client_gid)?;
    tracing::info!("privileged socket listening on {}", socket_path.display());

    serve(listener, client_uid, token).await;

    fs::remove_file(&socket_path)?;
    tracing::info!("privileged socket removed");
    Ok(())
}

/// Creates the parent directory and binds a fresh listener at `path`,
/// removing the socket file a previous run left behind.
fn bind(path: &Path) -> io::Result<UnixListener> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    remove_stale_socket(path)?;
    UnixListener::bind(path)
}

/// Removes a socket left behind by an earlier run. Refuses to touch anything
/// that is not a socket file.
fn remove_stale_socket(path: &Path) -> io::Result<()> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };

    if !metadata.file_type().is_socket() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} exists and is not a socket", path.display()),
        ));
    }

    fs::remove_file(path)
}

/// The control socket stays owned by root but is group-owned by the client
/// user's group with `0660`, so the unprivileged main process can connect
/// while other system users cannot. `SO_PEERCRED` then checks the actual peer
/// uid, so file access and process identity are verified separately.
fn restrict_socket(path: &Path, client_gid: u32) -> io::Result<()> {
    chown(path, None, Some(client_gid))?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o660))
}

/// Accepts connections until the token is cancelled. Every connection must
/// present the client uid through `SO_PEERCRED`; anything else is logged and
/// dropped without reading a single byte.
async fn serve(listener: UnixListener, client_uid: u32, token: CancellationToken) {
    let started = Instant::now();
    let connections = Arc::new(Semaphore::new(MAX_CONNECTIONS));

    loop {
        tokio::select! {
            _ = token.cancelled() => return,
            result = listener.accept() => match result {
                Ok((stream, _addr)) => {
                    let permit = match Arc::clone(&connections).try_acquire_owned() {
                        Ok(permit) => permit,
                        Err(_) => {
                            tracing::warn!("connection limit reached, dropping connection");
                            continue;
                        }
                    };
                    handle_connection(stream, client_uid, started, permit);
                }
                Err(error) => tracing::warn!(%error, "accept failed"),
            },
        }
    }
}

/// Checks the kernel-provided credentials of one connection. A peer that is
/// not the one uid the helper serves is dropped at once; an authorized peer
/// gets its requests served on that connection.
fn handle_connection(
    stream: UnixStream,
    client_uid: u32,
    started: Instant,
    permit: OwnedSemaphorePermit,
) {
    let cred = match peer::peer_cred(stream.as_raw_fd()) {
        Ok(cred) => cred,
        Err(error) => {
            tracing::warn!(%error, "connection dropped: peer credentials unavailable");
            return;
        }
    };

    if !peer::is_authorized(&cred, client_uid) {
        tracing::warn!(
            uid = cred.uid,
            pid = cred.pid,
            expected_uid = client_uid,
            "connection dropped: unauthorized client"
        );
        return;
    }

    tracing::info!(uid = cred.uid, pid = cred.pid, "client connected");
    tokio::spawn(serve_connection(stream, started, permit));
}

/// Serves one authorized connection: NDJSON requests in, one response per
/// request out. The connection closes when the client goes away, when a
/// request takes longer than `REQUEST_TIMEOUT`, or when a message breaks the
/// framing. The permit is held for the whole connection, so it releases
/// exactly when the connection ends.
async fn serve_connection(stream: UnixStream, started: Instant, _permit: OwnedSemaphorePermit) {
    let (read_half, mut write_half) = tokio::io::split(stream);
    let mut reader = BufReader::new(read_half);

    loop {
        let message = match timeout(REQUEST_TIMEOUT, read_message(&mut reader)).await {
            Ok(Ok(message)) => message,
            Ok(Err(error)) => {
                match error {
                    CodecError::TooLarge => {
                        tracing::warn!("request exceeds the message limit, closing connection");
                        let response = Response::error(
                            None,
                            ErrorObject {
                                code: ErrorCode::PayloadTooLarge,
                                message: format!("message exceeds {MAX_MESSAGE_BYTES} bytes"),
                            },
                        );
                        if let Err(error) = write_response(&mut write_half, &response).await {
                            tracing::warn!(%error, "response write failed");
                        }
                    }
                    CodecError::Truncated => tracing::warn!("connection closed mid-message"),
                    CodecError::Io(error) => tracing::warn!(%error, "request read failed"),
                }
                return;
            }
            Err(_elapsed) => {
                tracing::info!("request timeout, closing connection");
                return;
            }
        };

        let Some(line) = message else {
            tracing::debug!("client closed the connection");
            return;
        };

        let response = match Request::parse(&line) {
            Ok(request) => handler::handle(&request, started),
            Err(error) => {
                tracing::warn!(error = %error, "request rejected");
                error.into_response()
            }
        };

        if let Err(error) = write_response(&mut write_half, &response).await {
            tracing::warn!(%error, "response write failed, closing connection");
            return;
        }
    }
}

/// Serializes one response and writes it as a single NDJSON line.
async fn write_response<W>(writer: &mut W, response: &Response) -> io::Result<()>
where
    W: AsyncWrite + Unpin,
{
    let line = serde_json::to_vec(response).expect("responses always serialize");
    write_message(writer, &line).await
}

/// Resolves on SIGTERM (systemd, docker stop) and on Ctrl+C.
async fn shutdown_signal() {
    let ctrl_c = tokio::signal::ctrl_c();

    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("install SIGTERM handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read as _;
    use std::os::unix::fs::MetadataExt;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::time::Duration;

    /// Uid of the user running the tests, which is the uid every test socket
    /// reports as its peer.
    fn own_uid() -> u32 {
        // SAFETY: `geteuid` has no preconditions and never fails.
        unsafe { libc::geteuid() }
    }

    /// Gid of the user running the tests, used as the client group.
    fn own_gid() -> u32 {
        // SAFETY: `getegid` has no preconditions and never fails.
        unsafe { libc::getegid() }
    }

    fn test_socket(name: &str) -> PathBuf {
        std::env::temp_dir()
            .join(format!("heimdall-privileged-test-{}", std::process::id()))
            .join(name)
            .join("privileged.sock")
    }

    /// Connects to the control socket, retrying until the run task has bound
    /// it.
    async fn connect_when_ready(path: &Path) -> UnixStream {
        for _ in 0..1000 {
            match UnixStream::connect(path).await {
                Ok(stream) => return stream,
                Err(_) => tokio::task::yield_now().await,
            }
        }
        panic!("socket never came up");
    }

    #[tokio::test]
    async fn bind_creates_parent_directory() {
        let path = test_socket("creates-parent");
        let _ = fs::remove_dir_all(path.parent().unwrap());

        let listener = bind(&path).expect("bind listener");
        assert!(path.exists());

        drop(listener);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[tokio::test]
    async fn bind_removes_stale_socket() {
        let path = test_socket("stale");
        let _ = fs::remove_dir_all(path.parent().unwrap());

        let first = bind(&path).expect("first bind");
        drop(first);
        // A dropped listener leaves its socket file behind.
        assert!(path.exists());

        bind(&path).expect("second bind over stale socket");
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[tokio::test]
    async fn restrict_socket_grants_client_group() {
        let path = test_socket("restrict");
        let _ = fs::remove_dir_all(path.parent().unwrap());

        let listener = bind(&path).expect("bind listener");
        restrict_socket(&path, own_gid()).expect("restrict socket");

        let metadata = fs::metadata(&path).expect("socket metadata");
        let mode = metadata.permissions().mode() & 0o777;
        assert_eq!(mode, 0o660, "socket must be group-accessible");
        assert_eq!(
            metadata.gid(),
            own_gid(),
            "socket group must be the client group"
        );
        drop(listener);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn bind_refuses_regular_file() {
        let path = test_socket("regular-file");
        let _ = fs::remove_dir_all(path.parent().unwrap());
        fs::create_dir_all(path.parent().unwrap()).expect("create dir");
        fs::write(&path, b"not a socket").expect("write file");

        assert!(bind(&path).is_err());
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[tokio::test]
    async fn run_serves_client_with_own_uid() {
        let path = test_socket("own-uid");
        let _ = fs::remove_dir_all(path.parent().unwrap());
        let token = CancellationToken::new();

        let task = tokio::spawn(run(path.clone(), own_uid(), own_gid(), token.clone()));
        let mut stream = connect_when_ready(&path).await;

        // An authorized connection is served, so the peer sees an open stream.
        let mut buf = [0u8; 1];
        let read = timeout(Duration::from_millis(100), stream.read(&mut buf)).await;
        assert!(read.is_err(), "authorized connection was closed");

        token.cancel();
        task.await.expect("run task").expect("run result");
        assert!(!path.exists());

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[tokio::test]
    async fn run_drops_client_with_other_uid() {
        let path = test_socket("other-uid");
        let _ = fs::remove_dir_all(path.parent().unwrap());
        let token = CancellationToken::new();

        let task = tokio::spawn(run(path.clone(), own_uid() + 1, own_gid(), token.clone()));
        let mut stream = connect_when_ready(&path).await;

        // An unauthorized connection is dropped at once: the first read sees
        // end of stream instead of blocking.
        let mut buf = [0u8; 1];
        let read = timeout(Duration::from_millis(100), stream.read(&mut buf)).await;
        assert!(
            matches!(read, Ok(Ok(0))),
            "unauthorized connection was not dropped"
        );

        token.cancel();
        task.await.expect("run task").expect("run result");
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[tokio::test]
    async fn handle_connection_rejects_foreign_uid() {
        let (mut client, server) = std::os::unix::net::UnixStream::pair().expect("socket pair");
        server.set_nonblocking(true).expect("nonblocking");
        let server = UnixStream::from_std(server).expect("tokio stream");
        let permit = Arc::new(Semaphore::new(1))
            .try_acquire_owned()
            .expect("permit");

        // The pair reports the test process uid, so a client uid of anything
        // else must drop the connection.
        handle_connection(server, own_uid() + 1, Instant::now(), permit);

        let mut buf = [0u8; 1];
        let read = client.read(&mut buf).expect("read");
        assert_eq!(read, 0, "unauthorized connection stayed open");
    }

    /// Boots the helper on a test socket and returns a connected authorized
    /// client, its shutdown token and the socket path.
    async fn connected_client(name: &str) -> (UnixStream, CancellationToken, PathBuf) {
        let path = test_socket(name);
        let _ = fs::remove_dir_all(path.parent().unwrap());
        let token = CancellationToken::new();

        let task = tokio::spawn(run(path.clone(), own_uid(), own_gid(), token.clone()));
        let stream = connect_when_ready(&path).await;

        // Keep the run task reachable for shutdown through the token only.
        tokio::spawn(async move {
            let _ = task.await;
        });

        (stream, token, path)
    }

    /// Sends one request as an NDJSON line and returns the parsed response.
    async fn exchange(stream: &mut UnixStream, json: &str) -> Response {
        let mut line = json.as_bytes().to_vec();
        line.push(b'\n');
        stream.write_all(&line).await.expect("write request");
        read_response(stream).await
    }

    /// Reads one NDJSON response line and parses it.
    async fn read_response(stream: &mut UnixStream) -> Response {
        let mut reader = BufReader::new(&mut *stream);
        let line = timeout(Duration::from_millis(500), read_message(&mut reader))
            .await
            .expect("response in time")
            .expect("no transport failure")
            .expect("connection stayed open");
        serde_json::from_slice(&line).expect("response is valid json")
    }

    #[tokio::test]
    async fn answers_system_ping() {
        let (mut stream, token, path) = connected_client("ping").await;

        let response = exchange(
            &mut stream,
            r#"{"version":1,"id":"req-001","operation":"system.ping","payload":{}}"#,
        )
        .await;

        assert_eq!(
            response.status,
            heimdall_protocol::ResponseStatus::Success
        );
        assert_eq!(
            response.id.map(|id| id.as_str().to_owned()),
            Some("req-001".into())
        );
        assert_eq!(response.data, Some(serde_json::json!({"pong": true})));

        token.cancel();
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[tokio::test]
    async fn answers_system_info() {
        let (mut stream, token, path) = connected_client("info").await;

        let response = exchange(
            &mut stream,
            r#"{"version":1,"id":"req-1","operation":"system.info","payload":{}}"#,
        )
        .await;

        assert_eq!(
            response.status,
            heimdall_protocol::ResponseStatus::Success
        );
        let data = response.data.expect("data");
        assert_eq!(
            data.get("protocol_version"),
            Some(&serde_json::json!(heimdall_protocol::PROTOCOL_VERSION))
        );

        token.cancel();
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[tokio::test]
    async fn rejects_wrong_protocol_version() {
        let (mut stream, token, path) = connected_client("version").await;

        let response = exchange(
            &mut stream,
            r#"{"version":2,"id":"req-7","operation":"system.ping","payload":{}}"#,
        )
        .await;

        assert_eq!(response.status, heimdall_protocol::ResponseStatus::Error);
        assert_eq!(
            response.error.expect("error").code,
            ErrorCode::UnsupportedVersion
        );
        assert_eq!(
            response.id.map(|id| id.as_str().to_owned()),
            Some("req-7".into())
        );

        token.cancel();
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[tokio::test]
    async fn rejects_unknown_operation() {
        let (mut stream, token, path) = connected_client("unknown-op").await;

        let response = exchange(
            &mut stream,
            r#"{"version":1,"id":"req-1","operation":"system.exec","payload":{}}"#,
        )
        .await;

        assert_eq!(
            response.error.expect("error").code,
            ErrorCode::UnknownOperation
        );

        token.cancel();
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[tokio::test]
    async fn refuses_unimplemented_operation() {
        let (mut stream, token, path) = connected_client("unimplemented").await;

        let response = exchange(
            &mut stream,
            r#"{"version":1,"id":"req-1","operation":"nginx.reload","payload":{}}"#,
        )
        .await;

        assert_eq!(
            response.error.expect("error").code,
            ErrorCode::UnsupportedOperation
        );

        token.cancel();
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[tokio::test]
    async fn answers_garbage_and_keeps_serving() {
        let (mut stream, token, path) = connected_client("garbage").await;

        let response = exchange(&mut stream, "this is not json").await;
        assert_eq!(response.status, heimdall_protocol::ResponseStatus::Error);
        assert_eq!(
            response.error.expect("error").code,
            ErrorCode::InvalidRequest
        );
        assert_eq!(response.id, None);

        // A broken request must not poison the connection.
        let response = exchange(
            &mut stream,
            r#"{"version":1,"id":"req-2","operation":"system.ping","payload":{}}"#,
        )
        .await;
        assert_eq!(
            response.status,
            heimdall_protocol::ResponseStatus::Success
        );

        token.cancel();
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[tokio::test]
    async fn drops_oversized_message() {
        let (mut stream, token, path) = connected_client("oversized").await;

        let mut line = vec![b'x'; MAX_MESSAGE_BYTES + 16];
        line.push(b'\n');
        // The helper closes mid-write by design, so a broken pipe here is
        // expected and not a failure.
        let _ = stream.write_all(&line).await;

        let response = read_response(&mut stream).await;
        assert_eq!(
            response.error.expect("error").code,
            ErrorCode::PayloadTooLarge
        );
        assert_eq!(response.id, None);

        // The connection is closed after an unrecoverable framing error.
        let mut reader = BufReader::new(&mut stream);
        let end = timeout(Duration::from_millis(500), read_message(&mut reader)).await;
        assert!(matches!(end, Ok(Ok(None))), "connection was not closed");

        token.cancel();
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
