"""Check the isolation driver's failure boundary with synthetic conditions."""

from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

DRIVER = Path(__file__).with_name("run.py")
# Inject a deterministic timeout where the independent observer reads a reply.
# This uses the real processes and cleanup path without depending on a timer.
TIMEOUT_CASE = """
import runpy, socket, sys
from unittest.mock import patch
sys.argv = sys.argv[1:]
with patch.object(socket.socket, "makefile", side_effect=socket.timeout("synthetic detail")):
    runpy.run_path(sys.argv[0], run_name="__main__")
"""


class DriverFailures(unittest.TestCase):
    def check_failure(self, args, message, env=None):
        try:
            result = subprocess.run(
                [sys.executable, "-I", *args], capture_output=True, env=env, timeout=60
            )
        except (OSError, subprocess.SubprocessError):
            raise self.failureException("driver failed to complete") from None
        # Compare booleans so a failed assertion cannot reproduce captured bytes.
        self.assertTrue(result.returncode == 1, "unexpected driver status")
        self.assertTrue(not result.stdout, "unexpected driver output")
        self.assertTrue(result.stderr == message.encode() + b"\n", "unexpected diagnostic")

    def test_unknown_arguments_are_not_echoed(self):
        self.check_failure([DRIVER, "--synthetic-detail"], "Invalid isolation test arguments")

    def test_missing_build_tool(self):
        with tempfile.TemporaryDirectory() as empty:
            self.check_failure([DRIVER], "Isolation build failed", {"PATH": empty})

    def test_build_tool_output_is_private(self):
        with tempfile.TemporaryDirectory() as folder:
            tool = Path(folder) / "rustfmt"
            tool.write_text("#!/bin/sh\necho synthetic-detail\necho synthetic-detail >&2\nexit 1\n")
            tool.chmod(0o700)
            self.check_failure([DRIVER], "Isolation build failed", {"PATH": folder})

    def test_unexpected_output_stops_even_a_successful_tool(self):
        with tempfile.TemporaryDirectory() as folder:
            tool = Path(folder) / "rustfmt"
            tool.write_text("#!/bin/sh\necho unexpected-test-output\n")
            tool.chmod(0o700)
            compiler = Path(folder) / "rustc"
            compiler.write_text('#!/bin/sh\n: > "$0.started"\nexit 1\n')
            compiler.chmod(0o700)
            self.check_failure([DRIVER], "Isolation build failed", {"PATH": folder})
            self.assertFalse((Path(folder) / "rustc.started").exists())

    def test_missing_fixture(self):
        with tempfile.TemporaryDirectory() as folder:
            copy = Path(folder) / "tests/macos/run.py"
            copy.parent.mkdir(parents=True)
            shutil.copyfile(DRIVER, copy)
            self.check_failure([copy], "Isolation test failed")

    def test_socket_timeout(self):
        self.check_failure(["-c", TIMEOUT_CASE, DRIVER], "Isolation check timed out")

    def test_local_mode_does_not_switch_users(self):
        self.check_failure(
            [DRIVER, "--separate-users"],
            "Separate users require an ephemeral GitHub-hosted Mac",
            {},
        )


if __name__ == "__main__":
    unittest.main()
