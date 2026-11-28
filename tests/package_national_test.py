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
    data_base = "https://example.org/maps/"
    tile = b"fixture payload"

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name) / "beta"
        self.app = self.root / "dist/beta_3"
        self.app.mkdir(parents=True)
        for file in ("deployment.js", "DATA-LICENSE.txt"):
            (self.app / file).write_bytes((package.ROOT / "dist/beta_3" / file).read_bytes())
        subprocess.run(["git", "init", "-q"], cwd=self.root, check=True)
        subprocess.run(["git", "add", "dist"], cwd=self.root, check=True)
        self.config = self.root / "out/beta_3/deployment.js"
        self.lite_source = (self.root / ".local-data/pages-size-2026-11-25/site/data/korea"
                            / package.LITE_DATASET)
        self.full_source = self.root.parent / "data/south-korea/derived/beta_3" / package.FULL_DATASET

    def write_dataset(self, source, dataset, *, quality=False):
        source.mkdir(parents=True)

        def descriptor(name, data, size_key, hash_key):
            path = source / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
            return dict(url=name, **{size_key: len(data), hash_key: hashlib.sha256(data).hexdigest()})

        payload = descriptor("tile.gz", self.tile, "compressedByteLength", "sha256")

        def node(name, key, children):
            page = dict(key=key, datasetId=dataset, children=children, terrain={"mesh": payload})
            return dict(key=key, **descriptor(name, json.dumps(page).encode(), "pageBytes", "pageSha256"))

        child = node("child.json", "8/220/100", [])
        root = node("root.json", "7/110/50", [child])
        subway = descriptor("subway/seoul-0.bin.gz", b"rail fixture", "compressedByteLength", "sha256")
        for name in ("sources.json", "station-catalog.json"):
            (source / name).write_text("{}")
        manifest = dict(datasetId=dataset, roots=[root], subway=[{"key": "subway:0", "mesh": subway}],
                        sourcesUrl="sources.json", subwayStationsUrl="station-catalog.json")
        if quality:
            (source / "quality.json").write_text("{}")
            manifest["qualityUrl"] = "quality.json"
        (source / "manifest.json").write_text(json.dumps(manifest))

    def package(self, *opts):
        with patch.object(package, "ROOT", self.root), patch.object(sys, "argv", ["package", *opts]):
            package.main()

    def assert_selected(self, dataset):
        config = self.config.read_text()
        self.assertIn(f"deployment.defaultDataset = {json.dumps(dataset)};", config)
        self.assertIn("deployment.subway = false;", config)

    def assert_no_subway(self, dataset_root):
        manifest = json.loads((dataset_root / "manifest.json").read_bytes())
        self.assertEqual(manifest["subway"], [])
        self.assertNotIn("subwayStationsUrl", manifest)
        files = json.loads((dataset_root / "files.json").read_bytes())["files"]
        self.assertNotIn("subway/seoul-0.bin.gz", {f["url"] for f in files})
        self.assertNotIn("station-catalog.json", {f["url"] for f in files})
        self.assertFalse((dataset_root / "subway").exists())
        self.assertFalse((dataset_root / "station-catalog.json").exists())

    def test_lite_default_layouts_and_failed_replacement(self):
        self.write_dataset(self.lite_source, package.LITE_DATASET)
        self.package()
        self.assert_selected(package.LITE_DATASET)
        bundled = self.root / "out/data/korea" / package.LITE_DATASET
        self.assert_no_subway(bundled)
        files = json.loads((bundled / "files.json").read_bytes())["files"]
        self.assertEqual({f["url"] for f in files}, {f.name for f in bundled.iterdir()} - {"files.json"})
        self.assertEqual(sum(f["url"] == "tile.gz" for f in files), 1)
        for f in files:
            self.assertEqual(hashlib.sha256((bundled / f["url"]).read_bytes()).hexdigest(), f["sha256"])
        self.assertNotIn("qualityUrl", json.loads((bundled / "manifest.json").read_bytes()))

        # Public packaging can also read a legacy manifest whose private files were withheld.
        (self.lite_source / "subway/seoul-0.bin.gz").unlink()
        (self.lite_source / "station-catalog.json").unlink()
        self.package("--data-base", self.data_base)
        external = self.root / "release-data" / package.LITE_DATASET
        self.assertFalse(bundled.exists())
        self.assert_no_subway(external)
        self.assertEqual(self.tile, (external / "tile.gz").read_bytes())
        self.assert_selected(package.LITE_DATASET)
        self.assertIn(self.data_base, self.config.read_text())
        (self.lite_source / "tile.gz").write_bytes(b"broken")
        with self.assertRaisesRegex(ValueError, "integrity"):
            self.package()
        (self.lite_source / "tile.gz").unlink()
        with self.assertRaises(FileNotFoundError):
            self.package()
        self.assertEqual(self.tile, (external / "tile.gz").read_bytes())
        self.assertIn(self.data_base, self.config.read_text())

        (self.lite_source / "manifest.json").unlink()
        self.package("--site-only", "--data-base", self.data_base)
        self.assertFalse(bundled.exists())
        self.assertEqual(self.tile, (external / "tile.gz").read_bytes())
        self.assert_selected(package.LITE_DATASET)
        self.assertIn(self.data_base, self.config.read_text())

        asset = self.app / "DATA-LICENSE.txt"
        asset.unlink()
        asset.symlink_to(self.lite_source / "root.json")
        with self.assertRaisesRegex(ValueError, "Invalid site asset"):
            self.package("--site-only", "--data-base", self.data_base)
        self.assertIn(self.data_base, self.config.read_text())

    def test_explicit_full_and_source_inference(self):
        self.write_dataset(self.lite_source, package.LITE_DATASET)
        self.write_dataset(self.full_source, package.FULL_DATASET, quality=True)
        provided = self.root / "provided-source"
        self.write_dataset(provided, package.FULL_DATASET, quality=True)
        self.package("--source", str(provided), "--data-base", self.data_base)
        self.assert_selected(package.FULL_DATASET)
        external = self.root / "release-data" / package.FULL_DATASET
        self.assertTrue((external / "quality.json").is_file())
        self.assert_no_subway(external)

        self.package("--full")
        bundled = self.root / "out/data/korea" / package.FULL_DATASET
        self.assertTrue((bundled / "manifest.json").is_file())
        self.assert_no_subway(bundled)
        self.assert_selected(package.FULL_DATASET)
        with self.assertRaises((SystemExit, ValueError)):
            self.package("--full", "--source", str(self.lite_source))
        self.assertTrue((bundled / "manifest.json").is_file())
        self.assert_selected(package.FULL_DATASET)

        missing_quality = self.root / "missing-quality"
        self.write_dataset(missing_quality, package.FULL_DATASET)
        with self.assertRaisesRegex((KeyError, ValueError), "qualityUrl"):
            self.package("--source", str(missing_quality))
        self.assertTrue((bundled / "quality.json").is_file())

        self.package("--full", "--site-only", "--data-base", self.data_base)
        self.assertFalse(bundled.exists())
        self.assert_selected(package.FULL_DATASET)

    def test_rejects_reused_page_urls_and_duplicate_node_keys(self):
        self.write_dataset(self.lite_source, package.LITE_DATASET)
        self.package()
        previous = self.config.read_bytes()
        manifest_path = self.lite_source / "manifest.json"
        manifest = json.loads(manifest_path.read_bytes())
        root = manifest["roots"][0]
        for key, error in [("7/111/50", "does not match manifest"),
                           (root["key"], "Duplicate node key")]:
            with self.subTest(key=key):
                manifest["roots"] = [dict(root, key=key), root]
                manifest_path.write_text(json.dumps(manifest))
                with self.assertRaisesRegex(ValueError, error):
                    self.package("--data-base", self.data_base)
                self.assertEqual(self.config.read_bytes(), previous)
                self.assertFalse((self.root / "release-data").exists())

    def test_rejects_public_references_to_private_subway_files(self):
        self.write_dataset(self.lite_source, package.LITE_DATASET)
        self.package()
        manifest_path = self.lite_source / "manifest.json"
        manifest = json.loads(manifest_path.read_bytes())
        alias = self.lite_source / "alias.json"
        alias.symlink_to(self.lite_source / "subway/seoul-0.bin.gz")
        for path in ("subway/unlisted.gz", "station-catalog.json", "Station-Catalog.json", alias.name):
            with self.subTest(path=path):
                manifest_path.write_text(json.dumps(dict(manifest, sourcesUrl=path)))
                with self.assertRaisesRegex(ValueError, "Subway"):
                    self.package("--data-base", self.data_base)
                self.assert_no_subway(self.root / "out/data/korea" / package.LITE_DATASET)
                self.assertFalse((self.root / "release-data").exists())

    def test_interrupted_install_restores_both_previous_directories(self):
        self.write_dataset(self.lite_source, package.LITE_DATASET)
        self.package("--data-base", self.data_base)
        previous = self.config.read_bytes()
        existing = self.root / "release-data/previous"
        existing.write_text("retained")
        rename = Path.rename

        def interrupt_after_install(path, target):
            result = rename(path, target)
            if path.name == "site" and target == self.root / "out":
                raise KeyboardInterrupt
            return result

        with patch.object(Path, "rename", interrupt_after_install), self.assertRaises(KeyboardInterrupt):
            self.package("--data-base", "https://example.org/other/")

        self.assertEqual(self.config.read_bytes(), previous)
        self.assertEqual(existing.read_text(), "retained")


if __name__ == "__main__":
    unittest.main()
