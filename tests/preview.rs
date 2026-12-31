use std::io::Write;
use std::process::{Command, Output, Stdio};

const ARGS: &[&str] = &["preview", "--policy", "examples/policy.json"];
const REPO: &[u8] = include_bytes!("../examples/repository.json");
const ENV: &[u8] = include_bytes!("../examples/environment.json");
const OTHER: &[u8] = include_bytes!("../examples/denied.json");
const INVALID: &[u8] = b"{\"mode\":\"preview\",\"decision\":\"invalid\"}\n";

fn command() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_keygate"));
    command
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .env_clear()
        .env("GH_TOKEN", "synthetic-ambient-marker")
        .env("RUST_BACKTRACE", "1")
        .stderr(Stdio::piped());
    command
}

fn run(args: &[&str], input: &[u8]) -> Output {
    let mut child = command()
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    // Invalid invocations may close stdin before the parent finishes writing.
    if let Err(e) = child.stdin.take().unwrap().write_all(input) {
        assert_eq!(e.kind(), std::io::ErrorKind::BrokenPipe);
    }
    child.wait_with_output().unwrap()
}

fn check(output: Output, code: i32, expected: &[u8]) {
    assert_eq!(output.status.code(), Some(code));
    assert!(output.stdout == expected, "unexpected bytes on stdout");
    assert!(output.stderr.is_empty());
}

// T01. Each sample class returns one fixed line that carries the preview
// marker and nothing from the input. The error stream stays empty. Nothing is
// sent: the offline job runs this test with networking denied.
#[test]
fn t01_offline_samples_return_fixed_json_and_documented_exit_codes() {
    for (input, code, decision) in [
        (REPO, 0, "match"),
        (ENV, 2, "review"),
        (OTHER, 3, "deny"),
        (b"{}".as_slice(), 4, "invalid"),
    ] {
        let output = run(ARGS, input);
        assert_eq!(output.status.code(), Some(code));
        let line = format!("{{\"mode\":\"preview\",\"decision\":\"{decision}\"}}\n");
        assert!(
            output.stdout == line.as_bytes(),
            "unexpected bytes on stdout"
        );
        assert!(output.stderr.is_empty());
    }
}

#[test]
fn denials_do_not_identify_which_binding_changed() {
    for (field, replacement) in [
        ("/source/tenant", "another-tenant"),
        ("/source/project", "another-project"),
        ("/source/alias", "another-alias"),
        ("/target/repository", "another-owner/orders"),
        ("/target/name", "ANOTHER_NAME"),
    ] {
        let mut request: serde_json::Value = serde_json::from_slice(REPO).unwrap();
        *request.pointer_mut(field).unwrap() = replacement.into();
        let result = run(ARGS, &serde_json::to_vec(&request).unwrap());
        check(result, 3, b"{\"mode\":\"preview\",\"decision\":\"deny\"}\n");
    }
}

#[cfg(unix)]
#[test]
fn a_symlink_to_a_valid_policy_is_rejected() {
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(ARGS[2]);
    let link = std::env::temp_dir().join(format!("keygate-link-{}", std::process::id()));
    std::os::unix::fs::symlink(file, &link).unwrap();
    let output = run(&["preview", "--policy", link.to_str().unwrap()], REPO);
    std::fs::remove_file(link).unwrap();
    check(output, 4, INVALID);
}

#[test]
fn a_closed_output_pipe_fails_silently() {
    let input = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/repository.json");
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let output = command()
        .args(ARGS)
        .stdin(std::fs::File::open(input).unwrap())
        .stdout(writer)
        .output()
        .unwrap();
    check(output, 4, b"");
}

#[test]
fn invalid_input_cannot_appear_on_either_stream() {
    let mut request: serde_json::Value = serde_json::from_slice(REPO).unwrap();
    request["source"]["value"] = "synthetic-input-marker".into();
    for invalid in [
        serde_json::to_vec(&request).unwrap(),
        b"synthetic-input-marker".to_vec(),
        vec![0xff],
        vec![],
    ] {
        check(run(ARGS, &invalid), 4, INVALID);
    }
}

#[test]
fn invalid_invocations_and_paths_are_never_echoed() {
    for args in [
        &[][..],
        &["deliver"],
        &["preview"],
        &["preview", "--policy"],
        &["preview", "--policy", "-"],
        &["preview", "--policy", "examples"],
        &["preview", "--policy", "missing-synthetic-path"],
        &["preview", "--policy", "examples/policy.json", "--approve"],
        &["preview", "--value", "synthetic-argument-marker"],
        &["preview", "--policy", "examples/repository.json"],
        &["--help", "unexpected"],
    ] {
        check(run(args, REPO), 4, INVALID);
    }
}

#[test]
fn request_limit_does_not_truncate_suffixes_to_a_match() {
    let mut padded = REPO.to_vec();
    padded.resize(4096, b' ');
    check(
        run(ARGS, &padded),
        0,
        b"{\"mode\":\"preview\",\"decision\":\"match\"}\n",
    );
    padded.push(b' ');
    check(run(ARGS, &padded), 4, INVALID);
}

#[test]
fn policy_limit_does_not_truncate_suffixes_to_a_match() {
    let mut bytes = include_bytes!("../examples/policy.json").to_vec();
    bytes.resize(65_536, b' ');
    let path = std::env::temp_dir().join(format!("keygate-policy-{}.json", std::process::id()));
    let args = ["preview", "--policy", path.to_str().unwrap()];
    let mut file = std::fs::File::create_new(&path).unwrap();
    file.write_all(&bytes).unwrap();
    let exact = run(&args, REPO);
    file.write_all(b" ").unwrap();
    drop(file);
    let over = run(&args, REPO);
    std::fs::remove_file(path).unwrap();
    check(exact, 0, b"{\"mode\":\"preview\",\"decision\":\"match\"}\n");
    check(over, 4, INVALID);
}

#[test]
fn help_describes_the_offline_boundary_without_a_policy() {
    for args in [&["--help"][..], &["preview", "--help"]] {
        let result = run(args, b"");
        let help = String::from_utf8(result.stdout).unwrap();
        assert!(result.status.success());
        assert!(result.stderr.is_empty());
        assert!(help.contains("preview --policy"));
        assert!(help.contains("offline"));
        assert!(help.contains("synthetic"));
    }
}
