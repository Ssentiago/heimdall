//! Client identity on the other end of the control socket.

use std::ffi::CString;
use std::io;
use std::mem;
use std::os::fd::RawFd;
use std::ptr;

/// Credentials of a connected client. Filled in by the kernel from
/// `SO_PEERCRED`, so a client cannot forge them the way it could forge
/// anything sent over the socket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeerCred {
    pub uid: u32,
    pub pid: u32,
}

/// Reads the credentials of the process on the other end of a connected
/// stream. Fails when the kernel reports nothing, in which case the caller
/// must treat the client as unauthorized.
pub fn peer_cred(socket: RawFd) -> io::Result<PeerCred> {
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = mem::size_of::<libc::ucred>() as libc::socklen_t;

    // SAFETY: `socket` is a live socket fd and the call only writes into
    // `cred`, which is a valid `ucred` of the exact size passed in `len`.
    let rc = unsafe {
        libc::getsockopt(
            socket,
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            ptr::addr_of_mut!(cred).cast(),
            &mut len,
        )
    };

    if rc != 0 {
        return Err(io::Error::last_os_error());
    }

    Ok(PeerCred {
        uid: cred.uid,
        pid: cred.pid as u32,
    })
}

/// uid and gid of a resolved login name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UserIds {
    pub uid: u32,
    pub gid: u32,
}

/// Resolves a login name to its uid and gid through the system user database.
/// Returns `NotFound` when no such user exists.
pub fn resolve_user(name: &str) -> io::Result<UserIds> {
    let c_name = CString::new(name)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "user name contains NUL"))?;

    let mut passwd: libc::passwd = unsafe { mem::zeroed() };
    let mut result: *mut libc::passwd = ptr::null_mut();
    let mut buf = vec![0u8; 16 * 1024];

    // SAFETY: `passwd` and `buf` are valid writable memory, and `result` is a
    // valid out pointer. The buffer outlives the call and `passwd` may point
    // into it, but both are only read here and dropped together.
    let rc = unsafe {
        libc::getpwnam_r(
            c_name.as_ptr(),
            &mut passwd,
            buf.as_mut_ptr().cast(),
            buf.len(),
            &mut result,
        )
    };

    if rc != 0 {
        return Err(io::Error::from_raw_os_error(rc));
    }
    if result.is_null() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("user {name} does not exist"),
        ));
    }

    Ok(UserIds {
        uid: passwd.pw_uid,
        gid: passwd.pw_gid,
    })
}

/// Whether a client may talk to the helper. The whole trust model is one
/// check: the process uid must be the one uid the helper serves. Everything
/// else, including the pid, is informational.
pub fn is_authorized(cred: &PeerCred, client_uid: u32) -> bool {
    cred.uid == client_uid
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsRawFd;
    use std::os::unix::net::UnixStream as StdUnixStream;

    #[test]
    fn peer_cred_reports_own_uid_and_pid() {
        let (client, server) = StdUnixStream::pair().expect("socket pair");

        let cred = peer_cred(client.as_raw_fd()).expect("peer credentials");
        assert_eq!(cred.uid, unsafe { libc::geteuid() });
        assert_eq!(cred.pid, std::process::id());
        drop(server);
    }

    #[test]
    fn authorizes_only_the_client_uid() {
        let cred = PeerCred {
            uid: 1000,
            pid: 42,
        };

        assert!(is_authorized(&cred, 1000));
        assert!(!is_authorized(&cred, 1001));
        assert!(!is_authorized(&cred, 0));
    }

    #[test]
    fn resolves_own_user_name() {
        let uid = unsafe { libc::geteuid() };

        // SAFETY: `getpwuid_r` result is copied out of `passwd` by the helper
        // below before the buffers are dropped.
        let name = unsafe {
            let mut passwd: libc::passwd = mem::zeroed();
            let mut result: *mut libc::passwd = ptr::null_mut();
            let mut buf = vec![0u8; 16 * 1024];
            let rc = libc::getpwuid_r(
                uid,
                &mut passwd,
                buf.as_mut_ptr().cast(),
                buf.len(),
                &mut result,
            );
            assert_eq!(rc, 0);
            assert!(!result.is_null());
            let raw = passwd.pw_name;
            assert!(!raw.is_null());
            std::ffi::CStr::from_ptr(raw)
                .to_str()
                .expect("user name is utf-8")
                .to_owned()
        };

        let ids = resolve_user(&name).expect("resolve own user");
        assert_eq!(ids.uid, uid);
        assert_eq!(ids.gid, unsafe { libc::getegid() });
    }

    #[test]
    fn missing_user_is_not_found() {
        let error =
            resolve_user("heimdall-privileged-no-such-user").expect_err("user must not exist");
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }
}
