use std::io;
use std::os::fd::{FromRawFd, RawFd};
use std::os::unix::net::UnixListener;

const FIRST_FD: RawFd = 3;

pub fn systemd_listener() -> io::Result<Option<UnixListener>> {
    let fds = listen_fds(
        std::process::id(),
        std::env::var("LISTEN_PID").ok().as_deref(),
        std::env::var("LISTEN_FDS").ok().as_deref(),
    );
    if fds == 0 {
        return Ok(None);
    }
    std::env::remove_var("LISTEN_PID");
    std::env::remove_var("LISTEN_FDS");
    std::env::remove_var("LISTEN_FDNAMES");

    unsafe {
        if libc::fcntl(FIRST_FD, libc::F_SETFD, libc::FD_CLOEXEC) == -1 {
            return Err(io::Error::last_os_error());
        }
        let flags = libc::fcntl(FIRST_FD, libc::F_GETFL);
        if flags == -1 || libc::fcntl(FIRST_FD, libc::F_SETFL, flags | libc::O_NONBLOCK) == -1 {
            return Err(io::Error::last_os_error());
        }
    }

    let listener = unsafe { UnixListener::from_raw_fd(FIRST_FD) };
    Ok(Some(listener))
}

pub fn listen_fds(pid: u32, listen_pid: Option<&str>, listen_fds: Option<&str>) -> usize {
    if listen_pid.and_then(|value| value.parse::<u32>().ok()) != Some(pid) {
        return 0;
    }
    listen_fds
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0)
}
