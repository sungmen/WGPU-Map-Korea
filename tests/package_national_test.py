"""Exercise both deployment layouts and failed repackaging with a small dataset."""
import contextlib
import gzip
import hashlib
import importlib.util
import io
import json
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
from lib import public_metro, public_search

spec = importlib.util.spec_from_file_location("package_national", Path(__file__).resolve().parents[1]
                                             / "scripts/package-national.py")
package = importlib.util.module_from_spec(spec)
spec.loader.exec_module(package)
export_spec = importlib.util.spec_from_file_location("export_apartment_ids", Path(__file__).resolve().parents[1]
                                                    / "scripts/export-apartment-ids.py")
exporter = importlib.util.module_from_spec(export_spec)
export_spec.loader.exec_module(exporter)
search_spec = importlib.util.spec_from_file_location("export_place_search", Path(__file__).resolve().parents[1]
                                                   / "scripts/export-place-search.py")
search_export = importlib.util.module_from_spec(search_spec)
search_spec.loader.exec_module(search_export)


class NationalPackageTest(unittest.TestCase):
    data_base = "https://example.org/maps/"
    raw_tile = b"fixture payload"
    tile = gzip.compress(raw_tile, mtime=0)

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
        payload.update(byteLength=len(self.raw_tile), uncompressedSha256=hashlib.sha256(self.raw_tile).hexdigest())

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

    def package_lite(self, *opts):
        self.package("--source", str(self.lite_source), *opts)

    def write_refinement_dataset(self, root, dataset, *, detail):
        root.mkdir(parents=True)

        def page(z, x, y, *, children=(), building=None):
            key = f"{z}/{x}/{y}"
            west, north, east, south = [value / 2 ** z for value in (x, y, x + 1, y + 1)]
            origin = [west, 0, north]
            bounds = [west, north, east, south]
            overview = []
            if building is not None:
                meta = f"overview/{key}-0.json.gz"
                raw = json.dumps(dict(formatVersion=2, buildingRepresentation="footprint-v3",
                                      key=f"overview:{key}:0", origin=origin,
                                      sourceSlots={f"way/{building}": 1}, buildings=[dict(
                                          globalId=f"way/{building}", sourceSlot=1, source="unknown",
                                          name="신규 빌라", bounds=bounds, footprintSha256="a" * 64,
                                          terrainKeys=[], detailPieceKeys=[],
                                          vertexRange=[0, 12], indexRange=[0, 24])])).encode()
                compressed = gzip.compress(raw, mtime=0)
                path = root / meta
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(compressed)
                overview = [dict(key=f"overview:{key}:0", instanceCount=1, origin=origin, bounds=bounds,
                                 metadata=dict(url=meta, byteLength=len(raw), compressedByteLength=len(compressed),
                                               sha256=hashlib.sha256(compressed).hexdigest(),
                                               uncompressedSha256=hashlib.sha256(raw).hexdigest()))]
            relpath = f"nodes/{key}.json"
            node_path = root / relpath
            node_path.parent.mkdir(parents=True, exist_ok=True)
            raw = json.dumps(dict(key=key, datasetId=dataset, buildingRepresentation="footprint-v3",
                                  children=list(children), origin=origin, bounds=bounds,
                                  terrain=None, details=[], overview=overview)).encode()
            node_path.write_bytes(raw)
            return dict(key=key, origin=origin, bounds=bounds, url=relpath, pageBytes=len(raw),
                        pageSha256=hashlib.sha256(raw).hexdigest())

        branch = [page(13, x, y, building=i) for i, (x, y) in enumerate(
            ((x, y) for x in (6984, 6985) for y in (3178, 3179)), 1)] if detail else []
        for z in range(12, 6, -1):
            shift = 12 - z
            branch = [page(z, 3492 >> shift, 1589 >> shift, children=branch, building=1 if z == 12 else None)]
        branch.append(page(7, 108, 49, building=5))
        other = [page(13, 7048, 3192, building=6)] if detail else []
        for z in range(12 if detail else 11, 6, -1):
            shift = 13 - z
            other = [page(z, 7048 >> shift, 3192 >> shift, children=other)]
        branch.extend(other)
        (root / "manifest.json").write_text(json.dumps(dict(datasetId=dataset, roots=branch, rootZoom=7, leafZoom=13,
             sourcesUrl="sources.json", canonicalBuildings=6 if detail else 2, buildingRepresentation="footprint-v3")))
        (root / "sources.json").write_text(json.dumps(dict(snapshot=public_metro.OSM_SNAPSHOT, files=[dict(
            file=public_metro.OSM_FILE, sha256=public_metro.OSM_SHA256)])))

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

    def test_compact_grid_is_reconstructed_before_install_and_repack_is_capped(self):
        source = self.lite_source
        self.write_dataset(source, package.NATIONAL_LITE_DATASET)
        (source / "sources.json").write_text(json.dumps({
            "snapshot": public_metro.OSM_SNAPSHOT,
            "files": [{"file": public_metro.OSM_FILE, "sha256": public_metro.OSM_SHA256}],
        }))
        asset_root = Path(__file__).resolve().parents[1]
        (self.root / "package.json").write_text('{"type":"module"}')
        (self.app.parent / "pkg").mkdir()
        for name in ("korea_map.js", "korea_map_bg.wasm"):
            (self.app.parent / "pkg" / name).write_bytes((asset_root / "dist/pkg" / name).read_bytes())
        subprocess.run(["git", "add", "dist/pkg"], cwd=self.root, check=True)

        def payload(name, raw):
            compressed = gzip.compress(raw, mtime=0)
            (source / name).write_bytes(compressed)
            return dict(url=name, byteLength=len(raw), compressedByteLength=len(compressed),
                        sha256=hashlib.sha256(compressed).hexdigest(), uncompressedSha256=hashlib.sha256(raw).hexdigest())

        grid = payload("ground.gz", bytes(129 ** 2 * 4))
        valid = bytearray(129 ** 2)
        for sample in (130, 131, 259):
            valid[sample] = 1
        manifest_path = source / "manifest.json"
        manifest = json.loads(manifest_path.read_text())
        stub = manifest["roots"][0]
        origin = [110 / 128, 0, 50 / 128]
        bounds = [origin[0], origin[2], 111 / 128, 51 / 128]
        vertex_count = 129 ** 2
        mesh_bytes = vertex_count * 28 + 12

        def configure(mask):
            terrain = dict(key="terrain:7/110/50", origin=origin, bounds=bounds, gridSize=129,
                           vertexStride=28, vertexCount=vertex_count, indexCount=3, work=3, gpuBytes=mesh_bytes,
                           transientBytes=4_000_000, cpuBytes=mesh_bytes, ground=grid,
                           validity=payload("validity.gz", mask),
                           vertices=dict(url="unused-vertices.gz", byteLength=vertex_count * 28),
                           indices=dict(url="unused-indices.gz", byteLength=12))
            raw = json.dumps(dict(key=stub["key"], datasetId=manifest["datasetId"], origin=origin,
                                  bounds=bounds, children=[], terrain=terrain)).encode()
            (source / stub["url"]).write_bytes(raw)
            stub.update(pageBytes=len(raw), pageSha256=hashlib.sha256(raw).hexdigest())
            manifest_path.write_text(json.dumps(manifest))

        configure(valid)
        self.package_lite("--compact-terrain")
        self.assert_selected(package.COMPACT_TERRAIN_DATASET)
        old_config = self.config.read_bytes()
        v4 = self.root / "out" / "data/korea" / package.COMPACT_TERRAIN_DATASET
        v4_node = json.loads((v4 / stub["url"]).read_bytes())
        self.assertNotIn("indices", v4_node["terrain"])
        self.assertEqual(v4_node["datasetId"], package.COMPACT_TERRAIN_DATASET)
        with patch.object(package, "PORTFOLIO_SIZE_LIMIT", 1), contextlib.redirect_stderr(io.StringIO()) as failure:
            with self.assertRaises(SystemExit):
                self.package("--source", str(v4))
            self.assertIn("release budget", failure.getvalue())
        configure(bytes(len(valid)))
        with contextlib.redirect_stderr(io.StringIO()) as failure:
            with self.assertRaises(SystemExit):
                self.package_lite("--compact-terrain")
            self.assertIn("Generated terrain does not match the reserved mesh", failure.getvalue())
        self.assertEqual(self.config.read_bytes(), old_config)

    def test_default_lite_adds_national_footprints_and_preserves_gunpo_terrain(self):
        self.write_refinement_dataset(self.lite_source, package.LITE_DATASET, detail=False)
        self.write_refinement_dataset(self.full_source, package.FULL_DATASET, detail=True)
        self.package()
        self.assert_selected(package.NATIONAL_LITE_DATASET)
        bundled = self.root / "out/data/korea" / package.NATIONAL_LITE_DATASET
        manifest = json.loads((bundled / "manifest.json").read_bytes())
        self.assertEqual(manifest["derivedFromDatasetId"], package.LITE_DATASET)
        self.assertEqual(manifest["canonicalBuildings"], 6)
        self.assertIn("군포 금정", manifest["previewCoverage"]["regions"])
        self.assert_no_subway(bundled)
        coverage = json.loads(gzip.decompress((bundled / "coverage.json.gz").read_bytes()))
        self.assertEqual(coverage["datasetId"], package.NATIONAL_LITE_DATASET)
        self.assertIn([13, 6984, 3178, 1], coverage["tiles"])
        self.assertIn([13, 7048, 3192, 1], coverage["tiles"])
        # A second region is discovered from the donor, with no new terrain page.
        self.assertFalse((bundled / "nodes/13/7048/3192.json").exists())
        other = json.loads((bundled / "nodes/11/1762/798.json").read_bytes())
        self.assertEqual(other["children"], [])
        self.assertIsNone(other["terrain"])
        chunk, = other["overview"]
        self.assertEqual(chunk["detailZoom"], 13)
        self.assertEqual(chunk["key"], "overview:13/7048/3192:0")
        packed = (bundled / chunk["metadata"]["url"]).read_bytes()
        self.assertEqual(hashlib.sha256(packed).hexdigest(), chunk["metadata"]["sha256"])
        metadata = json.loads(gzip.decompress(packed))
        self.assertNotIn("sourceSlots", metadata)
        footprint, = metadata["buildings"]
        self.assertEqual((footprint["globalId"], footprint["name"], footprint["source"]),
                         ("way/6", "신규 빌라", "unknown"))
        self.assertEqual(footprint["vertexRange"], [0, 12])
        self.assertNotIn("footprintSha256", footprint)
        parent = json.loads((bundled / "nodes/12/3492/1589.json").read_bytes())
        self.assertEqual(len(parent["children"]), 4)
        for stub in parent["children"]:
            raw = (bundled / stub["url"]).read_bytes()
            self.assertEqual((len(raw), hashlib.sha256(raw).hexdigest()), (stub["pageBytes"], stub["pageSha256"]))
            donor_page = json.loads((self.full_source / stub["url"]).read_bytes())
            donor_metadata = donor_page["overview"][0]["metadata"]["url"]
            metadata = json.loads(raw)["overview"][0]["metadata"]["url"]
            self.assertTrue(metadata.startswith("refinement/gunpo/"))
            self.assertEqual((bundled / metadata).read_bytes(), (self.full_source / donor_metadata).read_bytes())
        outside = "nodes/7/108/49.json"
        before = json.loads((self.lite_source / outside).read_bytes())
        before["datasetId"] = package.NATIONAL_LITE_DATASET
        self.assertEqual(json.loads((bundled / outside).read_bytes()), before)
        self.assertEqual((bundled / "overview/7/108/49-0.json.gz").read_bytes(),
                         (self.lite_source / "overview/7/108/49-0.json.gz").read_bytes())
        self.assertFalse(json.loads((self.lite_source / "nodes/12/3492/1589.json").read_bytes())["children"])

        previous = (bundled / "files.json").read_bytes()
        self.package_lite("--refinement-source", str(self.full_source))
        self.assertEqual((bundled / "files.json").read_bytes(), previous)
        donor_metadata_path = self.full_source / "overview/13/7048/3192-0.json.gz"
        donor_metadata_bytes = donor_metadata_path.read_bytes()
        donor_metadata_path.write_bytes(donor_metadata_bytes[:-1])
        with self.assertRaisesRegex(ValueError, "Refinement metadata integrity mismatch"):
            self.package()
        self.assertEqual((bundled / "files.json").read_bytes(), previous)
        donor_metadata_path.write_bytes(donor_metadata_bytes)
        collision = self.lite_source / "refinement/gunpo/overview/13/6984/3178-0.json.gz"
        collision.parent.mkdir(parents=True)
        collision.write_bytes(b"unrelated file")
        with self.assertRaisesRegex(ValueError, "conflicts with the base dataset"):
            self.package()
        self.assertEqual((bundled / "files.json").read_bytes(), previous)
        (self.full_source / "sources.json").write_text("{}")
        with self.assertRaisesRegex(ValueError, "matching source snapshots"):
            self.package()
        self.assertEqual((bundled / "files.json").read_bytes(), previous)
        self.package("--site-only", "--data-base", self.data_base)
        self.assert_selected(package.NATIONAL_LITE_DATASET)
        self.package("--site-only", "--dataset", package.REFINED_LITE_DATASET, "--data-base", self.data_base)
        self.assert_selected(package.REFINED_LITE_DATASET)

    def test_legacy_lite_layouts_and_failed_replacement(self):
        self.write_dataset(self.lite_source, package.LITE_DATASET)
        self.package_lite()
        self.assert_selected(package.LITE_DATASET)
        bundled = self.root / "out/data/korea" / package.LITE_DATASET
        self.assert_no_subway(bundled)
        files = json.loads((bundled / "files.json").read_bytes())["files"]
        self.assertEqual({f["url"] for f in files}, {f.name for f in bundled.iterdir()} - {"files.json"})
        self.assertEqual(sum(f["url"] == "tile.gz" for f in files), 1)
        for f in files:
            self.assertEqual(hashlib.sha256((bundled / f["url"]).read_bytes()).hexdigest(), f["sha256"])
        self.assertNotIn("qualityUrl", json.loads((bundled / "manifest.json").read_bytes()))
        manifest = json.loads((bundled / "manifest.json").read_bytes())
        coverage = manifest["coverage"]
        self.assertEqual(coverage["url"], "coverage.json.gz")
        self.assertEqual(coverage["sha256"], next(f["sha256"] for f in files if f["url"] == "coverage.json.gz"))
        raw = gzip.decompress((bundled / coverage["url"]).read_bytes())
        self.assertEqual(len(raw), coverage["byteLength"])
        self.assertEqual(hashlib.sha256(raw).hexdigest(), coverage["uncompressedSha256"])
        self.assertEqual(json.loads(raw), dict(version=1, datasetId=package.LITE_DATASET, rootZoom=7, leafZoom=13,
                                              tiles=[[7, 110, 50, 2], [8, 220, 100, 2]]))

        # Public packaging can also read a legacy manifest whose private files were withheld.
        (self.lite_source / "subway/seoul-0.bin.gz").unlink()
        (self.lite_source / "station-catalog.json").unlink()
        self.package_lite("--data-base", self.data_base)
        external = self.root / "release-data" / package.LITE_DATASET
        self.assertFalse(bundled.exists())
        self.assert_no_subway(external)
        self.assertEqual(self.tile, (external / "tile.gz").read_bytes())
        self.assert_selected(package.LITE_DATASET)
        self.assertIn(self.data_base, self.config.read_text())
        (self.lite_source / "tile.gz").write_bytes(b"broken")
        with self.assertRaisesRegex(ValueError, "integrity"):
            self.package_lite()
        (self.lite_source / "tile.gz").unlink()
        with self.assertRaises(FileNotFoundError):
            self.package_lite()
        self.assertEqual(self.tile, (external / "tile.gz").read_bytes())
        self.assertIn(self.data_base, self.config.read_text())

        (self.lite_source / "manifest.json").unlink()
        self.package("--site-only", "--dataset", package.LITE_DATASET, "--data-base", self.data_base)
        self.assertFalse(bundled.exists())
        self.assertEqual(self.tile, (external / "tile.gz").read_bytes())
        self.assert_selected(package.LITE_DATASET)
        self.assertIn(self.data_base, self.config.read_text())

        asset = self.app / "DATA-LICENSE.txt"
        asset.unlink()
        asset.symlink_to(self.lite_source / "root.json")
        with self.assertRaisesRegex(ValueError, "Invalid site asset"):
            self.package("--site-only", "--dataset", package.LITE_DATASET, "--data-base", self.data_base)
        self.assertIn(self.data_base, self.config.read_text())

    def test_rejects_corrupt_or_oversized_data_before_replacing_site(self):
        source = self.lite_source
        self.write_dataset(source, package.LITE_DATASET)
        self.package_lite()
        bundled = self.root / "out/data/korea" / package.LITE_DATASET
        raw_root = (source / "root.json").read_bytes()
        raw_manifest = (source / "manifest.json").read_bytes()

        for problem, message in [("raw hash", "uncompressed integrity"),
                                 ("raw length", "uncompressed integrity"),
                                 ("gzip", "gzip integrity"),
                                 ("gzip padding", "gzip integrity"),
                                 ("gzip member", "gzip integrity"),
                                 ("page limit", "Invalid dataset file size")]:
            with self.subTest(problem=problem):
                page = json.loads(raw_root)
                manifest = json.loads(raw_manifest)
                payload = page["terrain"]["mesh"]
                compressed = self.tile
                if problem == "raw hash":
                    payload["uncompressedSha256"] = "0" * 64
                elif problem == "raw length":
                    payload["byteLength"] = 1
                elif problem in ("gzip", "gzip padding", "gzip member"):
                    compressed = {
                        "gzip": b"incompatible compressed tile",
                        "gzip padding": self.tile + b"\x00",
                        "gzip member": self.tile + gzip.compress(b"", mtime=0),
                    }[problem]
                    payload.update(compressedByteLength=len(compressed), sha256=hashlib.sha256(compressed).hexdigest())
                data = json.dumps(page).encode()
                manifest["roots"][0].update(pageBytes=len(data), pageSha256=hashlib.sha256(data).hexdigest())
                if problem == "page limit":
                    manifest["roots"][0]["pageBytes"] = package.MAX_NODE_BYTES + 1
                (source / "tile.gz").write_bytes(compressed)
                (source / "root.json").write_bytes(data)
                (source / "manifest.json").write_text(json.dumps(manifest))

                with self.assertRaisesRegex(ValueError, message):
                    self.package_lite()
                self.assertEqual((bundled / "tile.gz").read_bytes(), self.tile)

    def test_generated_dataset_paths_are_reserved(self):
        source = self.lite_source
        self.write_dataset(source, package.LITE_DATASET)
        manifest_path = source / "manifest.json"
        manifest = json.loads(manifest_path.read_bytes())
        manifest.update(coverage={"url": package.COVERAGE_PATH}, licenseUrl="old-license.txt", filesUrl="old-files.json")
        manifest_path.write_text(json.dumps(manifest))
        (source / package.COVERAGE_PATH).write_bytes(self.tile)
        self.package_lite()

        bundled = self.root / "out/data/korea" / package.LITE_DATASET
        published_manifest = (bundled / "manifest.json").read_bytes()
        published = json.loads(published_manifest)
        self.assertEqual(published["licenseUrl"], "DATA-LICENSE.txt")
        self.assertEqual(published["filesUrl"], "files.json")
        self.assertEqual(published["coverage"]["url"], package.COVERAGE_PATH)
        self.assertNotEqual((bundled / package.COVERAGE_PATH).read_bytes(), self.tile)

        root_path = source / "root.json"
        raw_root = root_path.read_bytes()
        page = json.loads(raw_root)
        page["terrain"]["mesh"]["url"] = package.COVERAGE_PATH
        raw = json.dumps(page).encode()
        root_path.write_bytes(raw)
        root = dict(manifest["roots"][0], pageBytes=len(raw), pageSha256=hashlib.sha256(raw).hexdigest())
        manifest_path.write_text(json.dumps(dict(manifest, roots=[root])))
        with self.assertRaisesRegex(ValueError, "conflicts with generated metadata"):
            self.package_lite()
        self.assertEqual((bundled / "manifest.json").read_bytes(), published_manifest)

        root_path.write_bytes(raw_root)
        (source / "FILES.JSON").write_text("{}")
        (source / "data-license.txt").mkdir()
        (source / "data-license.txt/sources.json").write_text("{}")
        for path in ("manifest.json", "FILES.JSON", "data-license.txt/sources.json"):
            with self.subTest(path=path):
                manifest_path.write_text(json.dumps(dict(manifest, sourcesUrl=path)))
                with self.assertRaisesRegex(ValueError, "conflicts with generated metadata"):
                    self.package_lite()
                self.assertEqual((bundled / "manifest.json").read_bytes(), published_manifest)

    def metro_geojson(self):
        groups = [dict(id=f"{network}:{index}", name=f"{network} {index}호선", network=network,
                       mode="subway", color="#123456", relations=1)
                  for network, count in public_metro.NETWORK_COUNTS.items() for index in range(1, count + 1)]
        groups[0]["relations"] += public_metro.EXPECTED_STATS["relations"] - len(groups)
        routes = [{key: route[key] for key in public_metro.ROUTE_FIELDS} for route in groups]
        features = []
        for is_line, count in ((True, 3756), (False, 986)):
            for index in range(count):
                route = routes[index % len(routes)]
                props = {key: route[key] for key in ("network", "mode", "color", "name")}
                props.update(osm_id=index + 1, osm_type="way" if is_line else "node", routes=[route],
                             kind="line" if is_line else "station")
                if is_line:
                    props["railway"] = "subway"
                geometry = (dict(type="LineString", coordinates=[[127, 37], [127.1, 37.1]]) if is_line
                            else dict(type="Point", coordinates=[127, 37]))
                features.append(dict(type="Feature", geometry=geometry, properties=props))
        return dict(type="FeatureCollection", features=features,
                    source=dict(public_metro.SOURCE_FIELDS, license_url=public_metro.ODBL_URL),
                    coverage=dict(criteria="OSM route and station fixture", route_groups=groups,
                                  stats=dict(public_metro.EXPECTED_STATS)))

    def write_metro_input(self, data):
        path = self.root / "metro-input.geojson"
        path.write_text(json.dumps(data, ensure_ascii=False, separators=(",", ":")), encoding="utf-8")
        return path

    def write_building_provenance(self, checksum):
        (self.lite_source / "sources.json").write_text(json.dumps(dict(
            snapshot=public_metro.OSM_SNAPSHOT, files=[dict(file=public_metro.OSM_FILE, sha256=checksum)])))

    def test_public_metro_is_a_separate_optional_site_dataset(self):
        self.write_dataset(self.lite_source, package.LITE_DATASET)
        self.write_building_provenance(public_metro.OSM_SHA256)
        path = self.write_metro_input(self.metro_geojson())
        raw = path.read_bytes()
        relative = public_metro.METRO_DIRECTORY
        metro = self.root / "out" / relative
        descriptor = dict(path=f"../{relative}/network.geojson", byteLength=len(raw),
                          sha256=hashlib.sha256(raw).hexdigest(), licensePath=f"../{relative}/DATA-LICENSE.txt")
        config = f"deployment.metro = {json.dumps(descriptor)};"

        self.package_lite("--metro", str(path))
        self.assertIn(config, self.config.read_text())
        self.assertEqual((metro / "network.geojson").read_bytes(), raw)
        notice = (metro / "DATA-LICENSE.txt").read_text()
        self.assertIn(public_metro.OSM_COPYRIGHT, notice)
        self.assertIn(public_metro.ODBL_URL, notice)
        self.assertIn("network.geojson", notice)
        buildings = self.root / "out/data/korea" / package.LITE_DATASET
        self.assert_no_subway(buildings)
        self.assertNotIn("metro", json.loads((buildings / "manifest.json").read_bytes()))

        self.package("--full", "--site-only", "--data-base", self.data_base, "--metro", str(path))
        self.assert_selected(package.FULL_DATASET)
        self.assertIn(config, self.config.read_text())
        self.assertEqual((metro / "network.geojson").read_bytes(), raw)
        self.assertFalse(buildings.exists())

        self.package_lite()
        self.assertIn("deployment.metro = null;", self.config.read_text())
        self.assertFalse(metro.exists())

    def test_public_metro_rejects_invalid_data_before_replacing_the_site(self):
        self.write_dataset(self.lite_source, package.LITE_DATASET)
        self.write_building_provenance(public_metro.OSM_SHA256)
        self.package_lite()
        previous = self.config.read_bytes()
        data = self.metro_geojson()
        path = self.root / "metro-input.geojson"

        def rejects(message):
            stderr = io.StringIO()
            with contextlib.redirect_stderr(stderr), self.assertRaises(SystemExit) as error:
                self.package_lite("--metro", str(path))
            self.assertEqual(error.exception.code, 2)
            self.assertIn(message, stderr.getvalue())
            self.assertEqual(self.config.read_bytes(), previous)
            self.assertFalse((self.root / "out/data/metro").exists())

        path.write_bytes(b" " * (public_metro.METRO_MAX_BYTES + 1))
        rejects("4 MiB")
        path.write_bytes(b'{"type":"FeatureCollection","type":"FeatureCollection"}')
        rejects("duplicate JSON fields")

        data["source"]["sha256"] = "0" * 64
        self.write_metro_input(data)
        rejects("pinned 2026-10-09 Geofabrik OSM snapshot")
        data["source"]["sha256"] = public_metro.OSM_SHA256

        groups = data["coverage"]["route_groups"]
        route = groups.pop()
        self.write_metro_input(data)
        rejects("all 36 OSM route groups")
        groups.append(route)

        position = data["features"][0]["geometry"]["coordinates"][0]
        position.append(-28)
        self.write_metro_input(data)
        rejects("invalid 2D track")
        position.pop()

        self.write_building_provenance("0" * 64)
        self.write_metro_input(data)
        rejects("Building and public metro data must use the same pinned")

    def test_output_manifest_keeps_browser_size_limit(self):
        self.write_dataset(self.lite_source, package.LITE_DATASET)
        self.package_lite()
        manifest_path = self.lite_source / "manifest.json"
        manifest = json.loads(manifest_path.read_bytes())
        manifest["padding"] = ""
        overhead = len(json.dumps(manifest, separators=(",", ":")))
        manifest["padding"] = "x" * (package.MAX_MANIFEST_BYTES - overhead)
        manifest_path.write_text(json.dumps(manifest, separators=(",", ":")))

        with self.assertRaisesRegex(ValueError, "Packaged dataset manifest exceeds its size limit"):
            self.package_lite()
        bundled = self.root / "out/data/korea" / package.LITE_DATASET
        self.assertNotIn("padding", json.loads((bundled / "manifest.json").read_bytes()))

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
        self.package_lite()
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
                    self.package_lite("--data-base", self.data_base)
                self.assertEqual(self.config.read_bytes(), previous)
                self.assertFalse((self.root / "release-data").exists())

    def test_rejects_public_references_to_private_subway_files(self):
        self.write_dataset(self.lite_source, package.LITE_DATASET)
        self.package_lite()
        manifest_path = self.lite_source / "manifest.json"
        manifest = json.loads(manifest_path.read_bytes())
        alias = self.lite_source / "alias.json"
        alias.symlink_to(self.lite_source / "subway/seoul-0.bin.gz")
        for path in ("subway/unlisted.gz", "station-catalog.json", "Station-Catalog.json", alias.name):
            with self.subTest(path=path):
                manifest_path.write_text(json.dumps(dict(manifest, sourcesUrl=path)))
                with self.assertRaisesRegex(ValueError, "Subway"):
                    self.package_lite("--data-base", self.data_base)
                self.assert_no_subway(self.root / "out/data/korea" / package.LITE_DATASET)
                self.assertFalse((self.root / "release-data").exists())

    def test_apartment_ids_are_indexed_and_stale_descriptor_is_removed(self):
        self.write_dataset(self.lite_source, package.LITE_DATASET)
        raw = b'{"way":[1,23],"relation":[2]}\n'
        compressed = gzip.compress(raw, mtime=0)
        sidecar = self.lite_source / package.APARTMENT_IDS
        sidecar.write_bytes(compressed)
        self.package_lite()
        bundled = self.root / "out/data/korea" / package.LITE_DATASET
        manifest = json.loads((bundled / "manifest.json").read_bytes())
        self.assertEqual(manifest["apartmentIds"], dict(url=package.APARTMENT_IDS, byteLength=len(raw),
                         compressedByteLength=len(compressed), sha256=hashlib.sha256(compressed).hexdigest(),
                         uncompressedSha256=hashlib.sha256(raw).hexdigest()))
        files = json.loads((bundled / "files.json").read_bytes())["files"]
        self.assertIn(dict(url=package.APARTMENT_IDS, byteLength=len(compressed),
                           sha256=hashlib.sha256(compressed).hexdigest()), files)
        self.assertEqual((bundled / package.APARTMENT_IDS).read_bytes(), compressed)
        sidecar.write_bytes(gzip.compress(b'{"way":[2,1],"relation":[]}'))
        with self.assertRaisesRegex(ValueError, "sorted"):
            self.package_lite()
        self.assertEqual((bundled / package.APARTMENT_IDS).read_bytes(), compressed)
        manifest_path = self.lite_source / "manifest.json"
        input_manifest = json.loads(manifest_path.read_bytes())
        input_manifest["apartmentIds"] = manifest["apartmentIds"]
        manifest_path.write_text(json.dumps(input_manifest))
        sidecar.unlink()
        self.package_lite()
        self.assertNotIn("apartmentIds", json.loads((bundled / "manifest.json").read_bytes()))
        self.assertFalse((bundled / package.APARTMENT_IDS).exists())

    def test_public_search_only_packages_verified_building_and_address_shards(self):
        self.write_dataset(self.lite_source, package.LITE_DATASET)
        source_hash = "a" * 64
        (self.lite_source / "sources.json").write_text(json.dumps({"files": [
            {"file": "sample.osm.pbf", "sha256": source_hash}]}))
        search = self.lite_source / "search"
        search.mkdir()
        (search / "local-stations.json").write_text("[]")

        def index(records):
            raw = json.dumps(records, ensure_ascii=False).encode()
            compressed = gzip.compress(raw, mtime=0)
            checksum = hashlib.sha256(compressed).hexdigest()
            url = f"search/000-{checksum[:16]}.json.gz"
            (self.lite_source / url).write_bytes(compressed)
            descriptor = dict(url=url, byteLength=len(raw), compressedByteLength=len(compressed),
                              sha256=checksum, uncompressedSha256=hashlib.sha256(raw).hexdigest())
            (search / "index.json").write_text(json.dumps(dict(version=1, sourceSha256=source_hash,
                                                              shards={"000": descriptor})))
            return url

        url = index([["building", "way/1", "시청", 127, 37, "세종대로 110"],
                     ["address", "way/1", "세종대로 110", 127, 37, "서울"]])
        self.package_lite()
        bundled = self.root / "out/data/korea" / package.LITE_DATASET
        manifest = json.loads((bundled / "manifest.json").read_bytes())
        files = {entry["url"] for entry in json.loads((bundled / "files.json").read_bytes())["files"]}
        self.assertEqual(manifest["searchIndexUrl"], "search/index.json")
        self.assertEqual({path for path in files if path.startswith("search/")}, {"search/index.json", url})
        self.assertFalse((bundled / "search/local-stations.json").exists())
        self.assertEqual((bundled / url).read_bytes(), (self.lite_source / url).read_bytes())

        index([["station", "node/1", "시청", 127, 37, "수도권 전철"]])
        with self.assertRaisesRegex(ValueError, "Invalid public search record"):
            self.package_lite()
        self.assertTrue((bundled / url).is_file())

    def test_shared_search_merges_pois_and_packages_one_catalog_for_both_releases(self):
        self.write_dataset(self.lite_source, package.LITE_DATASET)
        self.write_building_provenance(public_metro.OSM_SHA256)
        self.write_dataset(self.full_source, package.FULL_DATASET, quality=True)
        (self.full_source / "sources.json").write_bytes((self.lite_source / "sources.json").read_bytes())
        search = self.lite_source / "search"
        search.mkdir()
        building = ["building", "way/1", "박물관 본관", 127, 37, "서울"]
        address = ["address", "way/1", "서빙고로 137", 127, 37, "서울"]
        poi = ["poi", "node/2", "국립중앙박물관", 127, 37, "박물관 · 서울"]
        category_key = search_export.bucket("박물관")
        name_key = search_export.bucket("국립중앙박물관")
        untouched_key = search_export.bucket("서빙고로")
        base_shards = {}
        for key, row in ((category_key, building), (untouched_key, address)):
            entry, packed = search_export.pack_records(key, search_export.json_bytes([row]))
            (self.lite_source / entry["url"]).write_bytes(packed)
            base_shards[key] = entry
        base_index = search / "index.json"
        base_index.write_text(json.dumps(dict(version=1, sourceSha256=public_metro.OSM_SHA256, shards=base_shards)))
        original = base_index.read_bytes()
        poi_path = self.root / "pois.json"
        poi_path.write_text(json.dumps(dict(version=1, sourceSha256=public_metro.OSM_SHA256, records=[poi])))
        shared = self.root / "shared-search"
        search_export.merge_poi_search(self.lite_source, poi_path, shared)
        combined = (shared / public_search.SEARCH_INDEX).read_bytes()
        self.assertEqual(base_index.read_bytes(), original)
        catalog = public_search.validate_catalog(combined, public_metro.OSM_SHA256)["shards"]
        self.assertEqual(catalog[untouched_key], base_shards[untouched_key])
        for key, expected in ((category_key, [building, poi]), (name_key, [poi]), (untouched_key, [address])):
            entry = catalog[key]
            rows = public_search.decode_shard((shared / entry["url"]).read_bytes(), entry, public_search.PUBLIC_TYPES)
            self.assertEqual(rows, expected)

        out = self.root / "out"
        site_indexes = out / public_search.SHARED_SEARCH_PATH / public_search.SEARCH_INDEX
        config = f'deployment.searchBase = "../{public_search.SHARED_SEARCH_PATH}/";'
        self.package_lite("--search-source", str(shared))
        self.assertEqual(site_indexes.read_bytes(), combined)
        self.assertIn(config, self.config.read_text())
        notice = (out / public_search.SHARED_SEARCH_PATH / "DATA-LICENSE.txt").read_text()
        for value in (public_metro.OSM_COPYRIGHT, public_metro.ODBL_URL, public_metro.OSM_SHA256, public_search.SEARCH_INDEX):
            self.assertIn(value, notice)
        lite = out / "data/korea" / package.LITE_DATASET
        self.assertFalse((lite / public_search.SEARCH_INDEX).exists())
        self.assertNotIn("searchIndexUrl", json.loads((lite / "manifest.json").read_bytes()))

        metro = self.write_metro_input(self.metro_geojson())
        routing_url = "https://route.example.org/"
        release_options = self.root / "release options.args"
        release_options.write_text("\n".join((
            "--full", "--data-base", self.data_base, "--metro", str(metro),
            "--search-source", str(shared), "--routing-url", routing_url,
        )) + "\n", encoding="utf-8")
        self.package(f"@{release_options}")
        self.assertEqual(site_indexes.read_bytes(), combined)
        self.assertIn(config, self.config.read_text())
        self.assertIn(f"deployment.routingUrl = {json.dumps(routing_url)};", self.config.read_text())
        external = self.root / "release-data" / package.FULL_DATASET
        self.assertFalse((external / public_search.SEARCH_INDEX).exists())

        previous_config = self.config.read_bytes()
        previous_manifest = (external / "manifest.json").read_bytes()
        (self.full_source / "manifest.json").unlink()
        self.package(f"@{release_options}", "--site-only")
        self.assertEqual(self.config.read_bytes(), previous_config)
        self.assertEqual((external / "manifest.json").read_bytes(), previous_manifest)
        self.assertEqual(site_indexes.read_bytes(), combined)
        self.assertEqual((out / public_metro.METRO_DIRECTORY / "network.geojson").read_bytes(), metro.read_bytes())

        # A corrupt shared shard must leave the previous published site intact.
        with (shared / catalog[name_key]["url"]).open("ab") as stream:
            stream.write(b"\x00")
        stderr = io.StringIO()
        with contextlib.redirect_stderr(stderr), self.assertRaises(SystemExit):
            self.package(f"@{release_options}", "--site-only")
        self.assertIn("exceeds its size limit", stderr.getvalue())
        self.assertEqual(site_indexes.read_bytes(), combined)
        self.assertEqual(self.config.read_bytes(), previous_config)

    def test_routing_requires_a_public_https_directory_and_defaults_off(self):
        common = ("--site-only", "--data-base", self.data_base)
        self.package(*common)
        self.assertIn("deployment.routingUrl = null;", self.config.read_text())
        self.package(*common, "--routing-url", "https://route.example.org:8443/osrm/")
        previous = self.config.read_text()
        self.assertIn('deployment.routingUrl = "https://route.example.org:8443/osrm/";', previous)
        for url in ("http://route.example.org/", "https://name:pass@route.example.org/", "https://route.example.org/osrm",
                    "https://route.example.org/?", "https://route.example.org/#section", "https://route.example.org:bad/"):
            with self.subTest(url=url):
                stderr = io.StringIO()
                with contextlib.redirect_stderr(stderr), self.assertRaises(SystemExit):
                    self.package(*common, "--routing-url", url)
                self.assertIn("--routing-url requires an HTTPS directory URL", stderr.getvalue())
                self.assertEqual(self.config.read_text(), previous)

    def test_apartment_ids_export_matches_snapshot_and_is_deterministic(self):
        self.write_dataset(self.lite_source, package.LITE_DATASET)
        self.write_dataset(self.full_source, package.FULL_DATASET, quality=True)
        index = self.root / "index.sqlite"
        source_hash = "a" * 64
        provenance = dict(files=[dict(file="test.osm.pbf", sha256=source_hash)])
        (self.lite_source / "sources.json").write_text(json.dumps(provenance))
        (self.full_source / "sources.json").write_text(json.dumps(dict(files=[])))
        with sqlite3.connect(index) as db:
            db.executescript("""
                CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT);
                CREATE TABLE objects(kind INTEGER, id INTEGER, data BLOB, building INTEGER);
                CREATE TABLE buildings(gid TEXT PRIMARY KEY, properties BLOB);
            """)
            db.execute("INSERT INTO meta VALUES ('source', ?)", (source_hash,))
            for kind, osm_id, building_type, height_source in ((1, 23, "apartments", "unknown"),
                    (1, 1, "apartments", "unknown"), (2, 2, "apartments", "unknown"),
                    (2, 3, "apartments", "OSM height"), (1, 5, "commercial", "unknown")):
                wrapper = "Way" if kind == 1 else "Relation"
                obj = json.dumps({wrapper: {"tags": {"building": building_type}}}).encode()
                db.execute("INSERT INTO objects VALUES (?, ?, ?, 1)", (kind, osm_id, obj))
                props = json.dumps(dict(source=height_source)).encode()
                db.execute("INSERT INTO buildings VALUES (?, ?)", (f"{wrapper.lower()}/{osm_id}", props))
        destinations = [self.lite_source, self.full_source]
        manifest_paths = [dataset / "manifest.json" for dataset in destinations]
        originals = [path.read_bytes() for path in manifest_paths]
        with self.assertRaisesRegex(ValueError, "snapshot differs"):
            exporter.export_apartment_ids(index, destinations)
        for dataset in destinations:
            self.assertFalse((dataset / exporter.APARTMENT_IDS).exists())
            (dataset / "sources.json").write_text(json.dumps(provenance))
        manifest_paths[1].unlink()
        with self.assertRaisesRegex(FileNotFoundError, "manifest.json"):
            exporter.export_apartment_ids(index, destinations)
        self.assertEqual(manifest_paths[0].read_bytes(), originals[0])
        for dataset in destinations:
            self.assertFalse((dataset / exporter.APARTMENT_IDS).exists())
        manifest_paths[1].write_bytes(originals[1])

        exporter.export_apartment_ids(index, destinations)
        compressed = (self.lite_source / exporter.APARTMENT_IDS).read_bytes()
        raw = gzip.decompress(compressed)
        self.assertEqual(json.loads(raw), dict(way=[1, 23], relation=[2]))
        self.assertEqual((self.full_source / exporter.APARTMENT_IDS).read_bytes(), compressed)
        expected = dict(url=exporter.APARTMENT_IDS, byteLength=len(raw), compressedByteLength=len(compressed),
                        sha256=hashlib.sha256(compressed).hexdigest(), uncompressedSha256=hashlib.sha256(raw).hexdigest())
        updated = [path.read_bytes() for path in manifest_paths]
        for before, after in zip(originals, updated):
            manifest = json.loads(after)
            self.assertEqual(manifest.pop("apartmentIds"), expected)
            self.assertEqual(manifest, json.loads(before))

        exporter.export_apartment_ids(index, destinations)
        for dataset, manifest_bytes in zip(destinations, updated):
            self.assertEqual((dataset / exporter.APARTMENT_IDS).read_bytes(), compressed)
            self.assertEqual((dataset / "manifest.json").read_bytes(), manifest_bytes)

    def test_interrupted_install_restores_both_previous_directories(self):
        self.write_dataset(self.lite_source, package.LITE_DATASET)
        self.package_lite("--data-base", self.data_base)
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
            self.package_lite("--data-base", "https://example.org/other/")

        self.assertEqual(self.config.read_bytes(), previous)
        self.assertEqual(existing.read_text(), "retained")


def wgf2_chunk(origin, buildings):
    """Encode src/footprint_codec.rs's WGF2 layout for registered-height OSM squares."""
    def varint(out, value):
        while value >= 0x80:
            out.append(value & 0x7F | 0x80)
            value >>= 7
        out.append(value)

    def zigzag(value):
        return value * 2 if value >= 0 else -value * 2 - 1

    attributes, geometry, previous, cursor = bytearray(), bytearray(), 0, [0, 0]
    for building_id, ring in buildings:
        kind, number = building_id.split("/")
        # Source 0 of the chunk table, numeric ID, height equal to the rendered roof.
        attributes += bytes([0b1010_0000, ("gis", "way", "relation").index(kind)])
        varint(attributes, zigzag(int(number) - previous))
        previous = int(number)
        varint(attributes, 20_000 << 1)
        varint(attributes, 100)
        varint(geometry, 1)
        varint(geometry, 1 << 1)
        varint(geometry, len(ring))
        for point in ring:
            for axis in (0, 1):
                step = round((point[axis] - origin[axis * 2]) * 2**30)
                varint(geometry, zigzag(step - cursor[axis]))
                cursor[axis] = step
    out = bytearray(b"WGF2")
    varint(out, len(buildings))
    varint(out, 1)
    varint(out, len(b"OSM height"))
    out += b"OSM height"
    varint(out, len(attributes))
    return bytes(out + attributes + geometry)


class OutlineChunkVerificationTest(unittest.TestCase):
    def test_release_wasm_rebuilds_chunks_and_rejects_a_mismatched_descriptor(self):
        origin = [0.85, 0.0, 0.38]
        square = lambda x: [[x, 0.3801], [x + 1e-6, 0.3801], [x + 1e-6, 0.3801 + 1e-6], [x, 0.3801 + 1e-6]]
        raw = wgf2_chunk(origin, [("way/7", square(0.8501)), ("relation/9", square(0.8502))])
        with tempfile.TemporaryDirectory() as temp:
            (Path(temp) / "chunk.gz").write_bytes(gzip.compress(raw, mtime=0))
            # A square is 2 roof triangles on 6 vertices and 4 walls of 4 vertices and 6 indices.
            chunk = dict(key="overview:13/0/0:0", vertexStride=28, vertexCount=2 * 22, indexCount=2 * 30,
                         work=2 * 30, gpuBytes=2 * (22 * 28 + 30 * 4), instanceStride=56, instanceCount=2,
                         outlines=dict(url="chunk.gz", byteLength=len(raw)))
            wasm = package.ROOT / "dist/pkg"
            with contextlib.redirect_stdout(io.StringIO()):
                ids = package.verify_outline_chunks(Path(temp), [(chunk["key"], origin, chunk, True)], wasm)
                self.assertEqual(ids, ["way/7", "relation/9"])
                self.assertEqual(package.verify_outline_chunks(
                    Path(temp), [(chunk["key"], origin, chunk, False)], wasm), [])
                with self.assertRaisesRegex(package.OutlineVerificationError, "does not match its descriptor"):
                    package.verify_outline_chunks(Path(temp), [(chunk["key"], origin, dict(chunk, instanceCount=3), True)], wasm)
                raw_v1 = b"WGF1" + raw[4:]
                (Path(temp) / "chunk.gz").write_bytes(gzip.compress(raw_v1, mtime=0))
                with self.assertRaisesRegex(package.OutlineVerificationError, "Outline chunk verification failed"):
                    package.verify_outline_chunks(Path(temp), [(chunk["key"], origin, chunk, True)], wasm)

    def test_outline_release_and_previous_packed_build_share_the_pinned_extract(self):
        self.assertEqual(package.REFRESHED_BUILDINGS_DATASET, "korea-261212-pages-outline-v6")
        self.assertIn("korea-261212-pages-shared-v5", package.REFRESHED_DATASETS)
        self.assertTrue(set(package.REFRESHED_DATASETS) <= set(package.COMPACT_DATASETS))

if __name__ == "__main__":
    unittest.main()
