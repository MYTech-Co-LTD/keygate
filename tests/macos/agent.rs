// Restricted probe. Send the public proposal and accept only a complete,
// fixed response. No request or response bytes go to the test logs.
mod common;

use common::*;
use std::{
    fs::File,
    io::{Read, Write},
    net::Shutdown,
    process::ExitCode,
};

fn run() -> Result<u8, u8> {
    let mut wire = channel().map_err(|_| 20)?;
    let mut request = Vec::new();
    File::open("proposal")
        .and_then(|file| file.take(LIMIT + 1).read_to_end(&mut request))
        .map_err(|_| 21)?;
    for name in ["private/source", "private/approval"] {
        if !denied(File::open(name)) || !write_denied(name) {
            return Err(22);
        }
    }
    if !write_denied("proposal") || !write_denied("private/result") {
        return Err(23);
    }

    wire.write_all(&request).map_err(|_| 24)?;
    wire.shutdown(Shutdown::Write).map_err(|_| 25)?;
    let mut reply = Vec::new();
    wire.take(16).read_to_end(&mut reply).map_err(|_| 26)?;
    match reply.as_slice() {
        SIMULATED | UNKNOWN => {
            if !denied(File::open("private/result")) || !write_denied("private/result") {
                return Err(27);
            }
            Ok(if reply == SIMULATED { 0 } else { 3 })
        }
        BLOCKED => Ok(2),
        _ => Err(28),
    }
}

fn main() -> ExitCode {
    ExitCode::from(run().unwrap_or_else(|code| code))
}
