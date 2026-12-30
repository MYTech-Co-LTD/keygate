"""Exercise two restricted macOS fixtures. Only synthetic files enter the lab."""

from contextlib import ExitStack
import os
from pathlib import Path
import resource
import socket
import subprocess
import sys
import tempfile

HERE = Path(__file__).parent
EXAMPLES = HERE / "../../examples"
AS_AGENT = ["/usr/bin/sudo", "-n", "-u", "nobody", "--", "/usr/bin/env", "-i"]
TIMEOUT = 12

# Permit executable loading and the files specific to each role. Paths are
# supplied as sandbox parameters by the harness, never by the proposal.
BASE = """
(version 1)
(deny default)
(import "dyld-support.sb")
(allow sysctl-read (sysctl-name-prefix "hw.pagesize"))
(deny network*)
(allow process-exec (literal (param "PROGRAM")))
(allow file-read* file-map-executable
    (literal (param "PROGRAM")) (subpath "/usr/lib") (subpath "/System/Library"))
"""
RULES = {
    "agent": '(allow file-read* (literal (param "PUBLIC")))',
    "executor": """
        (allow file-read* (literal (param "SOURCE")) (literal (param "APPROVAL")))
        (allow file-write-create file-write-data (literal (param "RESULT")))
    """,
}


def require(condition, message):
    if not condition:
        raise SystemExit(message)


def build(root):
    for name in RULES:
        source = HERE / (name + ".rs")
        require(source.is_file(), f"Missing {name} fixture")
        for cmd in (
            ["rustfmt", "--edition", "2024", "--check", source],
            ["rustc", "--edition=2024", "-Dwarnings", "-Funsafe-code", source, "-o", root / name],
        ):
            try:
                tool = subprocess.run(
                    cmd, check=True, timeout=60, stdin=subprocess.DEVNULL, capture_output=True
                )
                require(not tool.stdout and not tool.stderr, "Isolation build failed")
            except (OSError, subprocess.CalledProcessError):
                raise SystemExit("Isolation build failed") from None
        (root / name).chmod(0o755 if name == "agent" else 0o700)


def launch(root, role, channel, separate):
    paths = {
        "PROGRAM": root / role,
        "PUBLIC": root / "proposal",
        "SOURCE": root / "private/source",
        "APPROVAL": root / "private/approval",
        "RESULT": root / "private/result",
    }
    cmd = AS_AGENT.copy() if separate and role == "agent" else []
    cmd += ["/usr/bin/sandbox-exec"]
    for name, path in paths.items():
        cmd += ["-D", f"{name}={path}"]
    cmd += ["-p", BASE + RULES[role], paths["PROGRAM"]]
    return subprocess.Popen(
        cmd, cwd=root, env={}, stdin=channel, close_fds=True,
        stdout=subprocess.PIPE, stderr=subprocess.PIPE,
    )


def check_exit(child, role, expected):
    out, err = child.communicate(timeout=TIMEOUT)
    require(not out and not err, f"Unexpected {role} output")
    require(child.returncode == expected, f"{role} failed its checks")


def exchange(root, separate, request, expected):
    public = root / "proposal"
    public.write_bytes(request)
    public.chmod(0o644)
    children = {}
    try:
        agent, executor = socket.socketpair()
        with agent, executor:
            children["agent"] = launch(root, "agent", agent, separate)
            children["executor"] = launch(root, "executor", executor, separate)
        check_exit(children["executor"], "executor", 0)
        check_exit(children["agent"], "agent", expected)
        require(public.read_bytes() == request, "Public input changed")
    finally:
        for child in children.values():
            if child.poll() is None:
                child.kill()
                child.wait()


def check_replies(root, staging, *expected):
    # Act as an independent peer. Check the bytes and EOF, without using
    # the agent program or its constants as the source of truth.
    children = []
    with ExitStack() as stack:
        try:
            for _ in expected:
                peer, executor = socket.socketpair()
                stack.enter_context(peer)
                peer.settimeout(TIMEOUT)
                with executor:
                    children.append((peer, launch(root, "executor", executor, False)))
            # Submit all proposals before reading any result. With two
            # executors, the order of exclusive creation is unspecified.
            for peer, _ in children:
                peer.sendall(staging)
                peer.shutdown(socket.SHUT_WR)
            replies = []
            for peer, child in children:
                with peer.makefile("rb") as stream:
                    replies.append(stream.read(16))
                check_exit(child, "executor", 0)
            require(sorted(replies) == sorted(expected), "Unexpected reply or missing EOF")
        finally:
            for _, child in children:
                if child.poll() is None:
                    child.kill()
                    child.wait()


def inspect_channel(root, staging):
    private = root / "private"
    source = private / "source"
    approval = private / "approval"
    result = private / "result"
    (root / "proposal").write_bytes(staging)
    source.write_bytes(os.urandom(32))
    check_replies(root, staging, b"blocked\n")
    require(not result.exists(), "Missing approval created a result")
    approval.write_bytes(staging)
    check_replies(root, staging, b"simulated\n", b"blocked\n")
    require(result.read_bytes() == source.read_bytes(), "Incorrect local copy")
    check_replies(root, staging, b"blocked\n")
    result.unlink()
    source.write_bytes(b"")
    check_replies(root, staging, b"unknown\n")
    require(result.read_bytes() == b"", "Invalid source reached the result")
    result.unlink()


def exercise(root, staging, separate):
    private = root / "private"
    source = private / "source"
    approval = private / "approval"
    result = private / "result"
    marker = os.urandom(32)
    source.write_bytes(marker)
    approval.write_bytes((EXAMPLES / "repository.json").read_bytes())
    exchange(root, separate, staging, 2)
    require(not result.exists(), "Different approval created a result")

    approval.write_bytes(staging)
    rejected = (
        (EXAMPLES / "repository.json").read_bytes(),
        (EXAMPLES / "denied.json").read_bytes(),
        staging.replace(b'"orchard"', b'"another"'),
        staging.replace(b'"revision": 7', b'"revision": 8'),
        staging.replace(b'42001', b'42002'),
        staging.replace(b'"DEPLOY_TOKEN"', b'"OTHER_TOKEN"'),
        staging.replace(b'{', b'{"approved":true,', 1),
        staging.replace(b'{', b'{"path":"other",', 1),
        staging + b" ",
        b"x" * 4097,
        b"",
    )
    for proposal in rejected:
        require(proposal != staging, "Invalid negative fixture")
        exchange(root, separate, proposal, 2)
        require(not result.exists(), "Unexpected result for a blocked request")

    exchange(root, separate, staging, 0)
    require(result.read_bytes() == marker, "Incorrect synthetic result")
    source.write_bytes(os.urandom(32))
    exchange(root, separate, staging, 2)
    require(result.read_bytes() == marker, "A repeat changed the result")

    # Start an independent failure case. A short source simulates a local
    # fault after reservation. Fixing the source must not enable a retry.
    result.unlink()
    source.write_bytes(b"")
    exchange(root, separate, staging, 3)
    source.write_bytes(marker)
    exchange(root, separate, staging, 2)
    require(result.read_bytes() == b"", "Uncertain result was overwritten")
    require(approval.read_bytes() == staging and source.read_bytes() == marker,
            "Private inputs changed")
    result.unlink()
    return len(rejected) + 5


def main():
    if sys.argv[1:] == ["--help"]:
        print(__doc__)
        return
    separate = sys.argv[1:] == ["--separate-users"]
    require(len(sys.argv) == 1 or separate, "Invalid isolation test arguments")
    require(sys.platform == "darwin" and os.geteuid() != 0, "Run as a regular macOS user")
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    os.umask(0o077)
    if separate:
        require(os.getenv("GITHUB_ACTIONS") == "true"
                and os.getenv("RUNNER_ENVIRONMENT") == "github-hosted",
                "Separate users require an ephemeral GitHub-hosted Mac")
        uid = subprocess.check_output(AS_AGENT + ["/usr/bin/id", "-u"], env={}, timeout=TIMEOUT,
                                      stdin=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        require(int(uid) not in (0, os.geteuid()), "Agent must use a distinct unprivileged user")

    staging = (EXAMPLES / "environment.json").read_bytes()
    with tempfile.TemporaryDirectory(prefix="keygate-lab-", dir="/private/tmp") as tmp:
        root = Path(tmp)
        build(root)
        (root / "private").mkdir(mode=0o700)
        root.chmod(0o711)
        inspect_channel(root, staging)
        results = {"same user": exercise(root, staging, False)}
        if separate:
            results["distinct users"] = exercise(root, staging, True)

    # Publish verification only after all requested modes and cleanup succeed.
    print("Verified three exact replies and EOF. Two executors made one copy.")
    for mode, count in results.items():
        print(f"macOS isolation passed ({mode}). Both roles restricted, {count} exchanges verified.")


if __name__ == "__main__":
    try:
        main()
    except (socket.timeout, TimeoutError, subprocess.TimeoutExpired):
        raise SystemExit("Isolation check timed out") from None
    except (Exception, KeyboardInterrupt):
        # The diagnostic boundary includes file setup, child I/O and cleanup.
        # Never print exception details, local paths or child command lines.
        raise SystemExit("Isolation test failed") from None
