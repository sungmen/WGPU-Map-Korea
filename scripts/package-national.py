"""Prepare the deployable site and the data actually reachable from its manifest."""
import argparse
import fcntl
import hashlib
import json
import re
import shutil
import subprocess
import tempfile
from pathlib import Path
from urllib.parse import urlsplit

ROOT = Path(__file__).resolve().parents[1]
DATASET = "korea-261009-footprint-v3"
DEFAULT_SOURCE = ROOT.parent / "data/south-korea/derived/beta_3" / DATASET


def write_json(path, value):
    path.write_text(json.dumps(value, ensure_ascii=False, separators=(",", ":")) + "\n",
                    encoding="utf-8")


def package_data(source, destination):
    source = source.resolve(strict=True)
    destination.mkdir(parents=True)
    files = {}

    def save(path, size=None, digest=None):
        if not re.fullmatch(r"[A-Za-z0-9_./-]+", path) or any(
                part in ("", ".", "..") for part in path.split("/")):
            raise ValueError(f"Invalid dataset path: {path}")
        if path not in files:
            src = (source / path).resolve(strict=True)
            if not src.is_relative_to(source):
                raise ValueError(f"File outside dataset: {path}")
            raw = src.read_bytes()
            files[path] = dict(url=path, byteLength=len(raw), sha256=hashlib.sha256(raw).hexdigest())
            target = destination / path
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(raw)
        record = files[path]
        if ((size is not None and record["byteLength"] != size) or
                (digest is not None and record["sha256"] != digest)):
            raise ValueError(f"Dataset integrity mismatch: {path}")

    def payloads(obj):
        if isinstance(obj, list):
            for item in obj:
                payloads(item)
        elif isinstance(obj, dict):
            if "url" in obj:
                save(obj["url"], obj["compressedByteLength"], obj["sha256"])
            else:
                for value in obj.values():
                    payloads(value)

    manifest = json.loads((source / "manifest.json").read_bytes())
    if manifest["datasetId"] != DATASET or not manifest["roots"]:
        raise ValueError("Expected a national footprint manifest with roots")
    nodes = list(manifest["roots"])
    visited = set()
    while nodes:
        node = nodes.pop()
        path = node["url"]
        save(path, node["pageBytes"], node["pageSha256"])
        if path in visited:
            continue
        visited.add(path)
        page = json.loads((destination / path).read_bytes())
        if page["datasetId"] != DATASET or page["key"] != node["key"]:
            raise ValueError(f"Node does not match manifest: {path}")
        nodes.extend(page.pop("children"))
        payloads(page)

    payloads(manifest["subway"])
    for field in ("qualityUrl", "sourcesUrl", "subwayStationsUrl"):
        save(manifest[field])

    manifest.update(licenseUrl="DATA-LICENSE.txt", filesUrl="files.json")
    write_json(destination / "manifest.json", manifest)
    shutil.copyfile(ROOT / "dist/beta_3/DATA-LICENSE.txt", destination / "DATA-LICENSE.txt")
    for path in ("manifest.json", "DATA-LICENSE.txt"):
        raw = (destination / path).read_bytes()
        files[path] = dict(url=path, byteLength=len(raw), sha256=hashlib.sha256(raw).hexdigest())
    write_json(destination / "files.json", dict(datasetId=DATASET, licenseUrl="DATA-LICENSE.txt",
                                                files=[files[k] for k in sorted(files)]))
    print(f"{len(visited):,} nodes, {len(files):,} indexed files, "
          f"{sum(f['byteLength'] for f in files.values()):,} indexed bytes")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, default=DEFAULT_SOURCE)
    parser.add_argument("--data-base", help="HTTPS parent directory for versioned datasets on a separate host")
    parser.add_argument("--site-only", action="store_true",
                        help="Package only the web app for an already hosted dataset")
    args = parser.parse_args()
    if args.site_only and not args.data_base:
        parser.error("--site-only requires --data-base")
    if args.data_base:
        url = urlsplit(args.data_base)
        if (url.scheme != "https" or not url.hostname or url.username or url.password or
                url.query or url.fragment or not url.path.endswith("/")):
            parser.error("--data-base requires an HTTPS directory URL ending in /")
    with tempfile.TemporaryDirectory(prefix=".national-package-", dir=ROOT) as tmp:
        staged = Path(tmp) / "next"
        site = staged / "site"
        dist = ROOT.resolve() / "dist"
        tracked = subprocess.check_output(["git", "ls-files", "-z", "--", "dist"], cwd=ROOT)
        for name in tracked.decode().split("\0"):
            if name:
                source = ROOT / name
                if source.is_symlink() or not source.resolve(strict=True).is_relative_to(dist):
                    raise ValueError(f"Invalid site asset: {name}")
                target = site / Path(name).relative_to("dist")
                target.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(source, target)
        if args.data_base:
            with (site / "beta_3/deployment.js").open("a", encoding="utf-8") as config:
                config.write(f"\ndeployment.dataBase = {json.dumps(args.data_base)};\n")
        (site / ".nojekyll").touch()
        outputs = [(site, ROOT / "out")]
        if not args.site_only:
            data_root = (staged if args.data_base else site) / "data/korea"
            package_data(args.source, data_root / DATASET)
            if args.data_base:
                outputs.insert(0, (data_root, ROOT / "release-data"))
        installed, backups = [], []
        # Serialize the short rename sequence. Readers only see validated directories.
        with (ROOT / ".national-package.lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            try:
                for prepared, target in outputs:
                    if target.exists():
                        backup = Path(tmp) / ("previous-" + target.name)
                        target.rename(backup)
                        backups.append((backup, target))
                    prepared.rename(target)
                    installed.append((target, prepared))
            except OSError:
                for current, original in reversed(installed):
                    current.rename(original)
                for backup, target in reversed(backups):
                    backup.rename(target)
                raise
    print("Site ready in out/")
    if args.data_base and not args.site_only:
        print(f"Upload release-data/{DATASET}/ to {args.data_base}{DATASET}/")


if __name__ == "__main__":
    main()
