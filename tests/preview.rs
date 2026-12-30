use std::io::Write;
use std::process::{Command, Output, Stdio};

const ARGS: &[&str] = &["preview", "--policy", "examples/policy.json"];
const REPO: &[u8] = include_bytes!("../examples/repository.json");
const ENV: &[u8] = include_bytes!("../examples/environment.json");
const OTHER: &[u8] = include_bytes!("../examples/denied.json");
const INVALID: &[u8] = b"{\"mode\":\"preview\",\"decision\":\"invalid\"}\n";

fn run(args: &[&str], input: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_keygate"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .env_clear()
        .env("GH_TOKEN", "synthetic-ambient-marker")
        .env("RUST_BACKTRACE", "1")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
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
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(expected)
    );
    assert!(output.stderr.is_empty());
}

#[test]
fn command_reports_all_results_as_fixed_json_and_exit_codes() {
    check(
        run(ARGS, ENV),
        2,
        b"{\"mode\":\"preview\",\"decision\":\"review\"}\n",
    );
    check(
        run(ARGS, OTHER),
        3,
        b"{\"mode\":\"preview\",\"decision\":\"deny\"}\n",
    );
    check(
        run(ARGS, REPO),
        0,
        b"{\"mode\":\"preview\",\"decision\":\"match\"}\n",
    );
    check(run(ARGS, b"{}"), 4, INVALID);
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
