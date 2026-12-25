"""Packs a release build for download: python3 tools/package.py linux-x64

Makes dist/chizchat-bot-<version>-<name>.tar.gz (.zip on Windows) from target/release, with the
guides, the examples and the licenses of every library inside the program.
"""
import json
import os
import shutil
import subprocess
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
WINDOWS = os.name == "nt"
LICENSE_FILES = ("LICEN", "COPYING", "NOTICE", "UNLICENSE")


def run(*command):
    return subprocess.run(command, cwd=ROOT, check=True, capture_output=True, encoding="utf-8").stdout


def licenses():
    host = next(l.split()[1] for l in run("rustc", "-vV").splitlines() if l.startswith("host:"))
    packages = json.loads(run("cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", host))["packages"]
    texts = {}
    out = ["chizchat-bot includes these libraries, and the Rust standard library (MIT OR Apache-2.0).\n"]
    for p in sorted(packages, key=lambda p: (p["name"], p["version"])):
        if p["source"] is None:
            continue  # this project
        out.append(f"{p['name']} {p['version']}: {p['license']} {p['repository'] or ''}".rstrip())
        for f in sorted(Path(p["manifest_path"]).parent.iterdir()):
            if f.is_file() and f.name.upper().startswith(LICENSE_FILES):
                text = f.read_text(encoding="utf-8", errors="replace").strip()
                texts.setdefault(text, []).append(p["name"])
    for text, names in texts.items():
        out.append(f"\n{'=' * 80}\n{', '.join(sorted(set(names)))}\n{'=' * 80}\n\n{text}")
    return "\n".join(out) + "\n"


def main(name):
    version = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
    dist = ROOT / "dist"
    folder = dist / f"chizchat-bot-{version}-{name}"
    shutil.rmtree(folder, ignore_errors=True)
    folder.mkdir(parents=True)
    program = "chizchat-bot.exe" if WINDOWS else "chizchat-bot"
    shutil.copy2(ROOT / "target" / "release" / program, folder / program)
    # Only files in git, so that nobody's own bot data can end up in a download.
    for path in run("git", "ls-files", "README.md", "LICENSE", "SECURITY.md", "docs", "examples", "contrib").splitlines():
        target = folder / path
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(ROOT / path, target)
    (folder / "THIRD-PARTY-LICENSES.txt").write_text(licenses(), encoding="utf-8")
    print(shutil.make_archive(str(folder), "zip" if WINDOWS else "gztar", dist, folder.name))


if len(sys.argv) != 2:
    sys.exit(__doc__)
main(sys.argv[1])
