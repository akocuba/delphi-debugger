"""Run the project checks without changing source files."""

import argparse
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
WIN32 = "i686-pc-windows-msvc"
# What a module may know. The architecture section of README explains why.
ALLOWED = {
    "symbols": set(),
    "values": {"symbols"},
    "session": {"symbols", "values"},
    "process": {"session", "windows-sys"},
    "server": {"process", "serde_json", "session", "symbols"},
    "fixtures": set(),
    "sample-program": {"windows-sys"},
}
TEST_ONLY = {"fixtures"}
UNSAFE_FILE = "crates/process/src/win32.rs"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--deny", action="store_true", help="also run cargo-deny")
    args = parser.parse_args()
    sample = ["-p", "sample-program", "--target", WIN32, "--locked"]
    others = ["--workspace", "--exclude", "sample-program", "--locked"]
    results = [
        run("Formatting", ["fmt", "--all", "--", "--check"]),
        run("Clippy", ["clippy", *others, "--all-targets", "--", "-D", "warnings"]),
        run("Clippy, Win32 sample", ["clippy", *sample, "--", "-D", "warnings"]),
        check_boundaries(),
        check_unsafe(),
        check_readme(),
        run("Win32 sample", ["build", *sample]),
        run_tests(["test", *others]),
        check_click(),
    ]
    if args.deny:
        results.append(run("Dependency audit", ["deny", "--locked", "check"]))
    if all(results):
        print("All checks passed.")
        return 0
    return 1


def run(label, command):
    action = command[0]
    if action in {"fmt", "clippy", "deny"} and not shutil.which("cargo-" + action):
        return report(label, "BLOCKED", f"cargo-{action} not found on PATH")
    code = subprocess.run(["cargo", *command], cwd=ROOT).returncode
    return report(label, "FAIL" if code else "OK", f"exit code {code}" if code else "")


def check_boundaries():
    label = "Module boundaries"
    command = ["cargo", "metadata", "--format-version", "1", "--locked", "--no-deps"]
    process = subprocess.run(command, cwd=ROOT, stdout=subprocess.PIPE)
    if process.returncode:
        return report(label, "FAIL", "cargo metadata failed")
    errors = find_violations(json.loads(process.stdout)["packages"])
    return report(label, "FAIL" if errors else "OK", ", ".join(errors))


def find_violations(packages):
    errors = [f"no rules for {p['name']}" for p in packages if p["name"] not in ALLOWED]
    for package in packages:
        allowed = ALLOWED.get(package["name"], set())
        for dependency in package["dependencies"]:
            name, kind = dependency["name"], dependency["kind"]
            if name not in allowed and not (kind == "dev" and name in TEST_ONLY):
                errors.append(f"{package['name']} -> {name} ({kind or 'normal'})")
    return errors


def check_unsafe():
    """The compiler bans unsafe code. This finds places that lift the ban."""
    found = [
        path.relative_to(ROOT).as_posix()
        for path in (ROOT / "crates").rglob("*.rs")
        if "sample-program" not in path.parts and "unsafe_code" in path.read_text("utf-8")
    ]
    wrong = sorted(set(found) - {UNSAFE_FILE})
    return report("Unsafe code", "FAIL" if wrong else "OK", ", ".join(wrong))


def check_readme():
    """The module table must name exactly the existing crates."""
    readme = (ROOT / "README.md").read_text("utf-8")
    named = set(re.findall(r"^\| \[`([\w-]+)`\]", readme, re.MULTILINE))
    crates = {path.parent.name for path in (ROOT / "crates").glob("*/Cargo.toml")}
    return report("Modules in README", "OK" if named == crates else "FAIL", ", ".join(sorted(named ^ crates)))


def run_tests(command):
    process = subprocess.Popen(
        ["cargo", *command], cwd=ROOT, stdout=subprocess.PIPE, encoding="utf-8", errors="replace"
    )
    passed, ignored = 0, []
    for line in process.stdout:
        print(line, end="")
        if match := re.match(r"test (.+) \.\.\. ignored(?:, (.*))?", line):
            ignored.append(f"{match[1]} ({match[2]})")
        elif line.startswith("test ") and line.rstrip().endswith("... ok"):
            passed += 1
    failed = process.wait() != 0
    summary = f"passed {passed}, skipped {len(ignored)}"
    if ignored:
        summary += ": " + "; ".join(ignored)
    return report("Tests", "FAIL" if failed or not passed else "OK", summary)


def check_click():
    code = subprocess.run([sys.executable, ROOT / "tools/check_click.py"], cwd=ROOT).returncode
    return report("Opening by double click", "FAIL" if code else "OK")


def report(label, status, reason=""):
    print(f"[{status}] {label}" + (f": {reason}" if reason else ""), flush=True)
    return status == "OK"


if __name__ == "__main__":
    sys.exit(main())
