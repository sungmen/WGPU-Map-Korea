"""Compact verified footprint metadata for lightweight browser releases."""

import json


# The source dataset keeps audit fields. The browser gets bounds and roof/floor
# positions from the unchanged packed instances and geometry payloads.
AUDIT_AND_DERIVED_FIELDS = (
    "footprintSha256", "sourceKey", "bounds", "center", "heightMeters",
)


def compact_footprint_metadata(raw: bytes) -> tuple[bytes, list[str]]:
    """Project verified UTF-8 JSON to browser fields and return its ordered OSM IDs.

    The caller verifies the original payload and recomputes the size and hashes
    of the compact JSON and its gzip envelope before publishing.
    """
    metadata = json.loads(raw)
    if (not isinstance(metadata, dict) or metadata.get("formatVersion") != 2
            or metadata.get("buildingRepresentation") != "footprint-v3"
            or not isinstance(metadata.get("buildings"), list) or not metadata["buildings"]):
        raise ValueError("Expected indexed footprint metadata")

    metadata.pop("sourceSlots", None)
    ids = []
    for building in metadata["buildings"]:
        if not isinstance(building, dict) or not isinstance(building.get("globalId"), str) or not building["globalId"]:
            raise ValueError("Footprint metadata is missing a canonical building ID")
        ids.append(building["globalId"])
        for key in ("terrainKeys", "detailPieceKeys"):
            if building.pop(key, []) != []:
                raise ValueError("Indexed footprints cannot have terrain or detail dependencies")
        for key in AUDIT_AND_DERIVED_FIELDS:
            building.pop(key, None)

    encoded = json.dumps(metadata, ensure_ascii=False, separators=(",", ":"), allow_nan=False).encode()
    return encoded, ids
