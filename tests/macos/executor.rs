// Test fixture. One operation, fixed paths, no command or path from the sender.
mod common;

use common::*;
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::OpenOptionsExt,
    process::ExitCode,
};

const STAGING: &[u8] = include_bytes!("../../examples/environment.json");

fn exact(mut input: impl Read) -> bool {
    let mut bytes = Vec::new();
    input
        .by_ref()
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .is_ok()
        && bytes == STAGING
}

fn transfer(mut destination: File) -> io::Result<()> {
    let mut marker = Vec::new();
    File::open("private/source")?
        .take(33)
        .read_to_end(&mut marker)?;
    if marker.len() != 32 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    destination.write_all(&marker)
}

fn decide(input: impl Read) -> &'static [u8] {
    if !exact(input) || !File::open("private/approval").is_ok_and(exact) {
        return BLOCKED;
    }
    let Ok(destination) = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open("private/result")
    else {
        return BLOCKED;
    };
    // A failed transfer keeps the reservation. Never overwrite or retry.
    if transfer(destination).is_ok() {
        SIMULATED
    } else {
        UNKNOWN
    }
}

fn main() -> ExitCode {
    let Ok(mut wire) = channel() else {
        return ExitCode::from(30);
    };
    if !denied(File::open("proposal"))
        || !write_denied("private/source")
        || !write_denied("private/approval")
    {
        return ExitCode::from(31);
    }
    let reply = decide(&mut wire);
    if wire.write_all(reply).is_err() {
        return ExitCode::from(32);
    }
    ExitCode::SUCCESS
}
