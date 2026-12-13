"""Read verified footprint payloads and replace their registered heights."""

import gzip
import hashlib
import json
import math
import struct

VERTEX_SIZE = 28
INSTANCE_SIZE = 56
EARTH_CIRCUMFERENCE = 40030228.88407185


def json_bytes(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"), allow_nan=False).encode()


def read_json(path):
    return json.loads(path.read_bytes())


def write(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def meter_scale(y):
    return math.cosh(math.pi * (1 - 2 * y)) / EARTH_CIRCUMFERENCE


def load_payload(dataset, entry):
    path = (dataset / entry["url"]).resolve(strict=True)
    if not path.is_relative_to(dataset):
        raise ValueError("Payload path escapes the source dataset")
    packed = path.read_bytes()
    if len(packed) != entry["compressedByteLength"] or sha(packed) != entry["sha256"]:
        raise ValueError(f"Payload digest mismatch at {path.name}")
    raw = gzip.decompress(packed)
    if len(raw) != entry["byteLength"] or sha(raw) != entry["uncompressedSha256"]:
        raise ValueError(f"Decoded payload digest mismatch at {path.name}")
    return raw


def save_payload(dataset, url, raw):
    compressed = gzip.compress(raw, compresslevel=6, mtime=0)
    write(dataset / url, compressed)
    return dict(url=url, byteLength=len(raw), compressedByteLength=len(compressed),
                sha256=sha(compressed), uncompressedSha256=sha(raw))


def set_registered_height(building, vertices, instance, origin_y, registered):
    old_floor = building["minHeight"]
    old_roof = building["renderHeight"]
    height = registered["height"]
    for offset in range(0, len(vertices), VERTEX_SIZE):
        y, z = struct.unpack_from("<ff", vertices, offset + 4)
        scale = meter_scale(origin_y + z)
        # The original wire mesh contains a base and a roof per polygon. Use
        # its original Y solely to find which plane each vertex belongs to.
        new_y = height * scale if y > (old_floor + old_roof) * scale * .5 else 0.
        struct.pack_into("<f", vertices, offset + 4, new_y)
    north, south = (struct.unpack_from("<f", instance, i)[0] + origin_y for i in (4, 12))
    roofs = [height * meter_scale(y) for y in (north, south)]
    struct.pack_into("<8f", instance, 16, 0., 0., 0., 0., *roofs, *roofs)
    building.update(source="vworld-building-register", height=height, renderHeight=height,
                    heightMeters=height, minHeight=0, geometricErrorMeters=height, levels=None)
