mod peer;

use std::fs;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::path::{Path, PathBuf};

use tokio::io::AsyncReadExt;
use tokio::net::{UnixListener, UnixStream};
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

/// Composition root of the privileged binary. Listens on a unix socket for
/// the main heimdall process and runs privileged operations on its behalf.
/// The protocol is not defined yet, so all a connection gets is a credentials
/// check and an open stream.
#[tokio::main]
async fn main() {
    tracing_subscriber::fmt::init();

    let client_uid = match peer::resolve_uid(CLIENT_USER) {
        Ok(uid) => uid,
        Err(error) => {
            tracing::error!(
                %error,
                user = CLIENT_USER,
                "client user cannot be resolved, refusing to serve anyone"
            );
            std::process::exit(1);
        }
    };
    tracing::info!(user = CLIENT_USER, client_uid, "client identity resolved");

    let token = CancellationToken::new();

    let watcher = tokio::spawn({
        let token = token.clone();
        async move {
            shutdown_signal().await;
            tracing::info!("shutdown signal received");
            token.cancel();
        }
    });

    if let Err(error) = run(PathBuf::from(SOCKET_PATH), client_uid, token.clone()).await {
        tracing::error!(%error, "privileged listener failed");
        std::process::exit(1);
    }

    let _ = watcher.await;
}

/// Binds the control socket and serves until the token is cancelled, then
/// removes the socket file and returns.
async fn run(socket_path: PathBuf, client_uid: u32, token: CancellationToken) -> io::Result<()> {
    let listener = bind(&socket_path)?;
    restrict_socket(&socket_path)?;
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

/// The control socket is owner-only until the protocol defines who the client
/// is and what it may ask for.
fn restrict_socket(path: &Path) -> io::Result<()> {
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
}

/// Accepts connections until the token is cancelled. Every connection must
/// present the client uid through `SO_PEERCRED`; anything else is logged and
/// dropped without reading a single byte.
async fn serve(listener: UnixListener, client_uid: u32, token: CancellationToken) {
    loop {
        tokio::select! {
            _ = token.cancelled() => return,
            result = listener.accept() => match result {
                Ok((stream, _addr)) => handle_connection(stream, client_uid),
                Err(error) => tracing::warn!(%error, "accept failed"),
            },
        }
    }
}

/// Checks the kernel-provided credentials of one connection. A peer that is
/// not the one uid the helper serves is dropped at once; an authorized peer
/// gets its connection held open until the client goes away.
fn handle_connection(stream: UnixStream, client_uid: u32) {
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
    tokio::spawn(hold_connection(stream));
}

/// Keeps an authorized connection open until the client closes it. This is
/// the placeholder for the request protocol that does not exist yet.
async fn hold_connection(mut stream: UnixStream) {
    let mut buf = [0u8; 1024];
    loop {
        match stream.read(&mut buf).await {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
    }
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
    use tokio::time::{timeout, Duration};

    /// Uid of the user running the tests, which is the uid every test socket
    /// reports as its peer.
    fn own_uid() -> u32 {
        // SAFETY: `geteuid` has no preconditions and never fails.
        unsafe { libc::geteuid() }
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

        let task = tokio::spawn(run(path.clone(), own_uid(), token.clone()));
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

        let task = tokio::spawn(run(path.clone(), own_uid() + 1, token.clone()));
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

        // The pair reports the test process uid, so a client uid of anything
        // else must drop the connection.
        handle_connection(server, own_uid() + 1);

        let mut buf = [0u8; 1];
        let read = client.read(&mut buf).expect("read");
        assert_eq!(read, 0, "unauthorized connection stayed open");
    }
}
