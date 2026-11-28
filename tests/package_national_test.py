"""Exercise both deployment layouts and failed repackaging with a small dataset."""
import hashlib
import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("package_national", Path(__file__).resolve().parents[1]
                                             / "scripts/package-national.py")
package = importlib.util.module_from_spec(spec)
spec.loader.exec_module(package)


class NationalPackageTest(unittest.TestCase):
    def test_layouts_and_failed_replacement(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            app = root / "dist/beta_3"
            app.mkdir(parents=True)
            for file in ("deployment.js", "DATA-LICENSE.txt"):
                (app / file).write_bytes((package.ROOT / "dist/beta_3" / file).read_bytes())
            subprocess.run(["git", "init", "-q"], cwd=root, check=True)
            subprocess.run(["git", "add", "dist"], cwd=root, check=True)
            source = root / "source"
            source.mkdir()
            tile = b"fixture payload"

            def descriptor(name, data, size_key, hash_key):
                (source / name).write_bytes(data)
                return dict(url=name, **{size_key: len(data), hash_key: hashlib.sha256(data).hexdigest()})

            payload = descriptor("tile.gz", tile, "compressedByteLength", "sha256")
            page = dict(key="7/110/50", datasetId=package.DATASET, children=[], terrain={"mesh": payload})
            node = descriptor("node.json", json.dumps(page).encode(), "pageBytes", "pageSha256")
            for name in ("sources.json", "quality.json", "stations.json"):
                (source / name).write_text("{}")
            manifest = dict(datasetId=package.DATASET, roots=[dict(key=page["key"], **node)], subway=[],
                            qualityUrl="quality.json", sourcesUrl="sources.json", subwayStationsUrl="stations.json")
            (source / "manifest.json").write_text(json.dumps(manifest))

            def run(*opts):
                with patch.object(package, "ROOT", root), patch.object(sys, "argv", ["package", "--source", str(source), *opts]):
                    package.main()

            run()
            bundled = root / "out/data/korea" / package.DATASET
            files = json.loads((bundled / "files.json").read_bytes())["files"]
            self.assertEqual({f["url"] for f in files}, {f.name for f in bundled.iterdir()} - {"files.json"})
            for f in files:
                self.assertEqual(hashlib.sha256((bundled / f["url"]).read_bytes()).hexdigest(), f["sha256"])
            run("--data-base", "https://example.org/maps/")
            external = root / "release-data" / package.DATASET
            self.assertFalse(bundled.exists())
            self.assertEqual(tile, (external / "tile.gz").read_bytes())
            config = root / "out/beta_3/deployment.js"
            self.assertIn("https://example.org/maps/", config.read_text())
            (source / "tile.gz").write_bytes(b"broken")
            with self.assertRaisesRegex(ValueError, "integrity"):
                run()
            (source / "tile.gz").unlink()
            with self.assertRaises(FileNotFoundError):
                run()
            self.assertEqual(tile, (external / "tile.gz").read_bytes())
            self.assertIn("https://example.org/maps/", config.read_text())

            run("--site-only", "--data-base", "https://example.org/maps/")
            self.assertFalse(bundled.exists())
            self.assertEqual(tile, (external / "tile.gz").read_bytes())
            self.assertIn("https://example.org/maps/", config.read_text())

            asset = app / "DATA-LICENSE.txt"
            asset.unlink()
            asset.symlink_to(source / "manifest.json")
            with self.assertRaisesRegex(ValueError, "Invalid site asset"):
                run("--site-only", "--data-base", "https://example.org/maps/")
            self.assertIn("https://example.org/maps/", config.read_text())


if __name__ == "__main__":
    unittest.main()
