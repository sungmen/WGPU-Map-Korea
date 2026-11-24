"""Collect original notices for the locked wasm32 release dependency tree."""
import json
import re
import shutil
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
TARGET = "wasm32-unknown-unknown"
vendor = ROOT / "dist/vendor"


def output(*args):
    return subprocess.check_output(args, cwd=ROOT, text=True)


metadata = json.loads(output("cargo", "metadata", "--locked", "--format-version", "1",
                             "--filter-platform", TARGET))
tree = output("cargo", "tree", "--locked", "--target", TARGET, "--edges", "normal,build",
              "--prefix", "none", "--format", "{p}", "--no-dedupe")
versions = {(p["name"], p["version"]): p for p in metadata["packages"]}
texts = {}
packages = set()
for line in tree.splitlines():
    name, version, *_ = line.split()
    package = versions[(name, version.removeprefix("v"))]
    if package["id"] != metadata["resolve"]["root"]:
        packages.add((name, package["version"]))

for name, version in sorted(packages):
    package = versions[(name, version)]
    folder = Path(package["manifest_path"]).parent
    if (name, version) == ("profiling", "1.0.18"):
        # Upstream commit recorded in the crate's .cargo_vcs_info.json.
        # The published crate omits the repository-level licence files.
        folder = ROOT / "scripts/licenses/profiling-1.0.18"
    files = sorted(p for p in folder.iterdir() if p.is_file() and
                   re.match(r"^(licen[cs]e|unlicense|copying|copyright|notices?)\b", p.name, re.I))
    if not files:
        raise ValueError(f"Missing original licence files for {name} {version}")
    for file in files:
        body = file.read_text(encoding="utf-8").rstrip()
        texts.setdefault(body, []).append(f"{name} {version} / {file.name}")

notice = ["WASM third-party notices", "Target: " + TARGET, ""]
for name, version in sorted(packages):
    notice.append(f"{name} {version} — {versions[(name, version)]['license']}")
for body, labels in texts.items():
    notice.extend(["", "=" * 72, *labels, "", body])
(vendor / "THIRD_PARTY_NOTICES.txt").write_text("\n".join(notice) + "\n", encoding="utf-8")
rust_docs = Path(output("rustc", "--print", "sysroot").strip()) / "share/doc/rust"
shutil.copyfile(rust_docs / "COPYRIGHT-library.html", vendor / "RUST-LIBRARY-COPYRIGHT.html")
print(f"Collected original notices for {len(packages)} crates and the Rust standard library")
