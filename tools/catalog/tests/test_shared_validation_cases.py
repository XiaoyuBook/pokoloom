"""Run the same raw inputs as loom_core, including parser failures."""

import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

from pokoloom_catalog.models import CatalogComplianceError, CatalogFormatError
from pokoloom_catalog.sources import load_json_strict
from pokoloom_catalog.validator import validate_catalog


class TestSharedValidationCases(unittest.TestCase):
    def test_invalid_encoding(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "invalid.json"
            path.write_bytes(b"\xff")
            with self.assertRaises(CatalogFormatError) as raised:
                load_json_strict(path)
            self.assertEqual(raised.exception.code, "invalid_json")

    def test_shared_cases(self):
        samples = ROOT / "samples"
        fixture = load_json_strict(samples / "catalog.validation.cases.json")
        self.assertEqual(fixture["schema_version"], "1.0.0")
        self.assertTrue(fixture["cases"])
        for case in fixture["cases"]:
            with self.subTest(name=case["name"]):
                try:
                    validate_catalog(load_json_strict(samples / case["input"]))
                except (CatalogFormatError, CatalogComplianceError) as exc:
                    compliance = isinstance(exc, CatalogComplianceError)
                    self.assertEqual(exc.exit_code, 3 if compliance else 2)
                    actual = {"valid": False, "class": "compliance" if compliance else "format", "code": exc.code}
                else:
                    actual = {"valid": True}
                self.assertEqual(actual, case["expected"])
