"""Keep existing heights when the two data sources describe buildings of different scales."""

from pathlib import Path
import runpy
import unittest

matcher = runpy.run_path(str(Path(__file__).resolve().parents[1] / "scripts/match-vworld-heights.py"))
height_conflicts = matcher["height_conflicts"]


class HeightConflictTest(unittest.TestCase):
    def test_large_height_and_floor_disagreements_in_both_directions(self):
        candidates = {1: (14.4, 1), 2: (126.0, 39)}
        direct = {1: 283.0, 2: 8.0}
        levels = {1: 55, 2: 2}

        conflicts = height_conflicts(candidates, direct, levels)

        self.assertEqual(set(conflicts), {1, 2})
        self.assertEqual(conflicts[1], {"osmHeight": 283.0, "officialHeight": 14.4,
                                        "osmLevels": 55, "officialLevels": 1})

    def test_keeps_height_candidates_without_a_corroborating_disagreement(self):
        candidates = {
            1: (14.4, None),
            2: (14.4, 1),
            3: (95.05, 12),
            4: (14.4, 80),
            5: (14.4, 53),
            6: (14.4, 1),
            7: (9.0, 1),
            8: (14.4, 19),
        }
        direct = {1: 283.0, 2: 283.0, 3: 95.0, 4: 283.0, 5: 283.0, 7: 18.0, 8: 30.0}
        levels = {1: 55, 2: None, 3: 24, 4: 55, 5: 55, 7: 8, 8: 30}

        self.assertEqual(height_conflicts(candidates, direct, levels), {})


if __name__ == "__main__":
    unittest.main()
