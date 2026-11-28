"""Collect MapLibre and the locked npm dependencies' original licence texts."""
import json
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def collect():
    packages = json.loads((ROOT / "package-lock.json").read_text(encoding="utf-8"))["packages"]
    upstream = (ROOT / "node_modules/maplibre-gl/LICENSE.txt").read_text(encoding="utf-8")
    notices = [upstream.rstrip(), "", "MapLibre npm dependency notices"]
    for path, locked in sorted(packages.items()):
        if not path or path == "node_modules/maplibre-gl":
            continue
        folder = ROOT / path
        package = json.loads((folder / "package.json").read_text(encoding="utf-8"))
        name, version = package["name"], package["version"]
        if version != locked["version"]:
            raise ValueError(f"Installed package differs from lockfile: {name} {version}")
        files = sorted(p for p in folder.iterdir() if p.is_file() and
                       re.match(r"^(licen[cs]e|unlicense|copying|copyright|notices?)\b", p.name, re.I))
        texts = [(file.name, file.read_text(encoding="utf-8")) for file in files]
        if (name, version) == ("murmurhash-js", "1.0.0"):
            # The npm tarball includes the complete MIT notice in its README.
            readme = (folder / "README.md").read_text(encoding="utf-8")
            texts.append(("README.md, License section", readme.split("## License (MIT)\n", 1)[1]))
        if not texts:
            raise ValueError(f"Missing original licence files for {name} {version}")
        notices.extend(["", "=" * 72, f"{name} {version} — {package['license']}"])
        for filename, body in texts:
            notices.extend([filename, "", "\n".join(line.rstrip() for line in body.strip().splitlines())])
    (ROOT / "dist/vendor/MAPLIBRE-LICENSE.txt").write_text("\n".join(notices) + "\n", encoding="utf-8")


if __name__ == "__main__":
    collect()
