import copy
import json
import unittest
from pathlib import Path

from pokoloom_catalog.validator import validate_catalog

ROOT = Path(__file__).parents[1]


class TestSharedValidationCases(unittest.TestCase):
    def test_cases_are_language_neutral_and_deterministic(self):
        fixture = json.loads((ROOT / "samples" / "catalog.validation.cases.json").read_text(encoding="utf-8"))
        base = json.loads((ROOT / "samples" / "catalog.sample.json").read_text(encoding="utf-8"))
        self.assertEqual(fixture["schema_version"], "1.0.0")
        for case in fixture["cases"]:
            value = copy.deepcopy(base)
            for mutation in case.get("mutations", []):
                target = value
                parts = mutation["path"].strip("/").split("/")
                for part in parts[:-1]: target = target[int(part)] if isinstance(target, list) else target[part]
                key = parts[-1]
                if mutation["op"] == "replace": target[int(key) if isinstance(target, list) else key] = mutation["value"]
                elif mutation["op"] == "add": target[int(key) if isinstance(target, list) else key] = mutation["value"]
            if case["valid"]:
                validate_catalog(value)
            else:
                with self.assertRaises(Exception): validate_catalog(value)
