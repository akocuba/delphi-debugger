"""Build the files to carry to another computer: dist/ and a zip with SHA256."""

import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
DIST = ROOT / "dist" / "delphi-debugger"
WIN32 = "i686-pc-windows-msvc"


def main():
    if git("status", "--porcelain"):
        sys.exit("Commit the changes first. The program shows the commit it was built from.")
    commit = git("rev-parse", "--short=10", "HEAD")
    cargo("build", "--release", "--locked", "-p", "server", commit=commit)
    cargo("build", "--release", "--locked", "-p", "sample-program", "--target", WIN32)
    shutil.rmtree(DIST.parent, ignore_errors=True)
    DIST.mkdir(parents=True)
    shutil.copy(ROOT / "target/release/delphi-debugger.exe", DIST)
    sample = ROOT / "target" / WIN32 / "release/sample-window.exe"
    example = ["run", "-q", "--locked", "-p", "fixtures", "--example", "add_debug_info", "--"]
    cargo(*example, str(sample), str(DIST / "ProgramTestowy.exe"))
    lines = [f"{digest(path)}  {path.name}" for path in sorted(DIST.iterdir())]
    (DIST / "SHA256SUMS.txt").write_text("\n".join(lines) + "\n", "utf-8")
    archive = Path(shutil.make_archive(f"{DIST}-{commit}", "zip", DIST.parent, DIST.name))
    print("\n".join(lines))
    print(f"{archive}\nSHA256 {digest(archive)}")


def git(*arguments):
    command = ["git", *arguments]
    return subprocess.run(command, cwd=ROOT, check=True, capture_output=True, text=True).stdout.strip()


def cargo(*arguments, commit=""):
    environment = {**os.environ, **({"DELPHI_DEBUGGER_COMMIT": commit} if commit else {})}
    subprocess.run(["cargo", *arguments], cwd=ROOT, check=True, env=environment)


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


if __name__ == "__main__":
    main()
