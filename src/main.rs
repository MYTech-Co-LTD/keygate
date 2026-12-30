use keygate::{Decision, MAX_POLICY_BYTES, MAX_REQUEST_BYTES, preview};
use std::{
    env,
    fs::{self, File},
    io::{self, IsTerminal, Read, Write},
    path::Path,
    process::ExitCode,
};

const HELP: &str = "\
KeyGate — offline GitHub Actions secret delivery preview

Usage
  keygate preview --policy FILE < REQUEST.json

Use synthetic fixtures only. No credentials are read or written.
A match is a simulation and grants no authority.

Results
  0  match     An exact rule matches
  2  review    An independent decision would be needed
  3  deny      No applicable rule
  4  invalid   Invalid invocation, input, policy or I/O

Try
  keygate preview --policy examples/policy.json < examples/repository.json
";

fn read_bounded(reader: impl Read, limit: usize) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    // The extra byte distinguishes an oversize stream from a valid prefix.
    reader.take(limit as u64 + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() <= limit).then_some(bytes)
}

fn run(path: &Path) -> Option<Decision> {
    let stdin = io::stdin();
    if stdin.is_terminal() || !fs::symlink_metadata(path).ok()?.is_file() {
        return None;
    }
    let file = File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let policy = read_bounded(file, MAX_POLICY_BYTES)?;
    let request = read_bounded(stdin.lock(), MAX_REQUEST_BYTES)?;
    Some(preview(&policy, &request))
}

fn respond(message: &str, code: u8) -> ExitCode {
    let mut output = io::stdout().lock();
    let result = output
        .write_all(message.as_bytes())
        .and_then(|()| output.flush());
    ExitCode::from(if result.is_ok() { code } else { 4 })
}

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).take(4).collect();
    let result = match args.as_slice() {
        [flag] if flag == "--help" => return respond(HELP, 0),
        [command, flag] if command == "preview" && flag == "--help" => return respond(HELP, 0),
        [command, flag, path] if command == "preview" && flag == "--policy" && path != "-" => {
            run(Path::new(path))
        }
        _ => None,
    };
    // Neither successful responses nor diagnostics may contain caller data.
    match result.unwrap_or(Decision::Invalid) {
        Decision::Match => respond("{\"mode\":\"preview\",\"decision\":\"match\"}\n", 0),
        Decision::Review => respond("{\"mode\":\"preview\",\"decision\":\"review\"}\n", 2),
        Decision::Deny => respond("{\"mode\":\"preview\",\"decision\":\"deny\"}\n", 3),
        Decision::Invalid => respond("{\"mode\":\"preview\",\"decision\":\"invalid\"}\n", 4),
    }
}
