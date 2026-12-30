// Both test programs get one end of an anonymous socket pair as standard input.
use std::{
    fs::OpenOptions,
    io::{self, ErrorKind},
    net::TcpListener,
    os::{fd::AsFd, unix::net::UnixStream},
};

pub const LIMIT: u64 = 4096;
pub const SIMULATED: &[u8] = b"simulated\n";
pub const BLOCKED: &[u8] = b"blocked\n";
pub const UNKNOWN: &[u8] = b"unknown\n";

pub fn denied<T>(result: io::Result<T>) -> bool {
    matches!(result, Err(err) if err.kind() == ErrorKind::PermissionDenied)
}

pub fn write_denied(path: &str) -> bool {
    // Test creation as well as modification. A missing approval must not
    // turn the check into an unrelated "file not found" error.
    denied(
        OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(path),
    )
}

pub fn channel() -> io::Result<UnixStream> {
    if !denied(TcpListener::bind(("127.0.0.1", 0))) {
        return Err(ErrorKind::PermissionDenied.into());
    }
    Ok(UnixStream::from(io::stdin().as_fd().try_clone_to_owned()?))
}
