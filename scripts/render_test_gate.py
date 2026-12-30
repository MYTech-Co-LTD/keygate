"""Generate the GitHub-hosted checks for KeyGate's standalone Rust CLI."""

import argparse
from pathlib import Path
import re

import yaml


ROOT = Path(__file__).resolve().parents[1]
WORKFLOW = ROOT / ".github/workflows/test-gate.yml"
CHECKOUT = "actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1"  # v7.0.1


def job(runner, commands):
    if runner not in ("ubuntu-24.04", "macos-15", "macos-15-intel"):
        raise ValueError("Choose a supported GitHub-hosted runner.")
    if not commands or not all(isinstance(c, str) and c.strip() for c in commands):
        raise ValueError("Each job requires nonempty commands.")
    return {
        "runs-on": runner,
        "timeout-minutes": 10,
        "steps": [
            {"uses": CHECKOUT, "with": {"persist-credentials": False}},
            *({"run": cmd} for cmd in commands),
        ],
    }


def render(spec):
    if spec["deploy"] != {"strategy": "none"} or not spec["layers"]:
        raise ValueError("The preview requires tests and cannot deploy.")
    if any(set(step) != {"cmd"} for step in spec["staticGate"]):
        raise ValueError("Static checks must be blocking commands.")

    runner = spec["runner"]
    jobs = {"gate-static": job(runner, [step["cmd"] for step in spec["staticGate"]])}
    for layer in spec["layers"]:
        name = layer["name"]
        key = f"test-{name}"
        if not re.fullmatch(r"[a-z][a-z0-9-]*", name) or key in jobs:
            raise ValueError("Use unique lowercase layer names.")
        if layer.get("needsApp", False) is not False or set(layer) - {
            "name", "cmd", "needsApp", "runner"
        }:
            raise ValueError("Only standalone CLI tests are supported.")
        jobs[key] = job(layer.get("runner", runner), [layer["cmd"]])
        jobs[key]["needs"] = ["gate-static"]

    workflow = {
        "name": "test-gate",
        "on": {"pull_request": {"branches": ["main"]}, "workflow_dispatch": None},
        "permissions": {"contents": "read"},
        "concurrency": {
            "group": "test-gate-${{ github.event_name }}-${{ github.ref }}",
            "cancel-in-progress": True,
        },
        "jobs": jobs,
    }
    header = "# Generated from testgate.manifest.yaml by scripts/render_test_gate.py\n"
    return (header + yaml.safe_dump(workflow, sort_keys=False, width=120)).encode()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="Fail on drift without writing.")
    args = parser.parse_args()
    try:
        expected = render(yaml.safe_load((ROOT / "testgate.manifest.yaml").read_bytes()))
    except (KeyError, TypeError, ValueError, yaml.YAMLError):
        raise SystemExit("Invalid testgate.manifest.yaml") from None
    if args.check:
        if not WORKFLOW.is_file() or WORKFLOW.read_bytes() != expected:
            raise SystemExit("Regenerate the workflow with python3 scripts/render_test_gate.py")
    else:
        WORKFLOW.parent.mkdir(parents=True, exist_ok=True)
        WORKFLOW.write_bytes(expected)


if __name__ == "__main__":
    main()
