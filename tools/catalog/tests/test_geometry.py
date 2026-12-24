"""Geometry, rotation invariants, and Fail-Closed placement permission tests."""

from __future__ import annotations

import copy
import json
from pathlib import Path
import sys
import unittest

TOOLS_CATALOG_DIR = Path(__file__).resolve().parents[1]
if str(TOOLS_CATALOG_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_CATALOG_DIR))

from pokoloom_catalog.models import (  # noqa: E402
    ALLOWED_ROTATION_MODES,
    CatalogFormatError,
    compute_rotation,
    parse_dimensions,
)
from pokoloom_catalog.validator import validate_catalog  # noqa: E402

SAMPLE_CATALOG_PATH = TOOLS_CATALOG_DIR / "samples" / "catalog.sample.json"


class TestGeometryAndPermissions(unittest.TestCase):
    def test_parse_dimensions_valid_and_invalid(self) -> None:
        self.assertEqual(parse_dimensions("1×1×1"), {"width": 1, "height": 1, "depth": 1})
        self.assertEqual(parse_dimensions("2x3X4"), {"width": 2, "height": 3, "depth": 4})
        self.assertEqual(parse_dimensions(" 10 × 2 × 5 "), {"width": 10, "height": 2, "depth": 5})

        for bad in ("0×1×1", "-1×1×1", "1×2", "1×2×3×4", "1.5×1×1", "", "abc"):
            with self.subTest(bad=bad):
                with self.assertRaises(CatalogFormatError):
                    parse_dimensions(bad)

    def test_rotation_invariants_across_modes_and_dimensions(self) -> None:
        expected_allowed = {
            "unknown": None,
            "none": [0],
            "2_way": [0, 90],
            "4_way": [0, 90, 180, 270],
        }
        dims_cases = [(1, 1, 1), (2, 1, 1), (2, 3, 4), (5, 2, 1)]
        for w, h, d in dims_cases:
            dims = {"width": w, "height": h, "depth": d}
            for mode in ALLOWED_ROTATION_MODES:
                with self.subTest(dims=dims, mode=mode):
                    rot = compute_rotation(dims, mode)
                    self.assertEqual(rot["mode"], mode)
                    self.assertEqual(rot["allowed_rotations"], expected_allowed[mode])

                    bounds = rot["bounds_by_deg"]
                    self.assertEqual(set(bounds.keys()), {"0", "90", "180", "270"})
                    for deg, b in bounds.items():
                        # Volume, height, and footprint area must always be conserved
                        self.assertEqual(b["height"], h)
                        self.assertEqual(b["width"] * b["depth"], w * d)
                        self.assertEqual(b["width"] * b["height"] * b["depth"], w * h * d)
                        if mode == "none" or deg in ("0", "180"):
                            self.assertEqual((b["width"], b["depth"]), (w, d))
                        else:
                            self.assertEqual((b["width"], b["depth"]), (d, w))

    def test_fail_closed_non_square_non_set_without_permission(self) -> None:
        """Non-square (2x1x1) non-set item without permission evidence:
        bounds_by_deg computes 4-way bounds, but rotation/install remain unknown and auto-build is disabled.
        Forcing auto_build_supported=True must be rejected by validator with exit code 2.
        """
        catalog = json.loads(SAMPLE_CATALOG_PATH.read_text(encoding="utf-8"))
        # Convert furn_bench_2x1x1 (2x1x1) into an unverified unknown-permission entry
        bench = next(p for p in catalog["placeables"] if p["id"] == "furn_bench_2x1x1")
        bench["rotation"] = compute_rotation(bench["dimensions"], "unknown")
        bench["placement_support"] = {
            "auto_build_supported": False,
            "install_type": "unknown",
            "unsupported_reason": "install_type_and_rotation_unverified",
        }
        # Theoretical bounds still swap width/depth at 90 and 270 degrees
        self.assertEqual(
            bench["rotation"]["bounds_by_deg"]["90"], {"width": 1, "height": 1, "depth": 2}
        )
        self.assertIsNone(bench["rotation"]["allowed_rotations"])
        # Conservative Fail-Closed state validates cleanly
        validate_catalog(catalog)

        # Negative case 1: forcing auto_build_supported=True while install_type='unknown'
        bad_unknown_install = copy.deepcopy(catalog)
        b1 = next(p for p in bad_unknown_install["placeables"] if p["id"] == "furn_bench_2x1x1")
        b1["placement_support"]["auto_build_supported"] = True
        b1["placement_support"]["unsupported_reason"] = None
        with self.assertRaises(CatalogFormatError) as ctx1:
            validate_catalog(bad_unknown_install)
        self.assertEqual(ctx1.exception.exit_code, 2)

        # Negative case 2: ground_standard but rotation.mode='unknown' cannot enable auto-build
        bad_unknown_rot = copy.deepcopy(catalog)
        b2 = next(p for p in bad_unknown_rot["placeables"] if p["id"] == "furn_bench_2x1x1")
        b2["placement_support"] = {
            "auto_build_supported": True,
            "install_type": "ground_standard",
            "unsupported_reason": None,
        }
        with self.assertRaises(CatalogFormatError) as ctx2:
            validate_catalog(bad_unknown_rot)
        self.assertEqual(ctx2.exception.exit_code, 2)

        # Negative case 3: wall_mount cannot enable auto-build
        bad_wall = copy.deepcopy(catalog)
        wall = next(p for p in bad_wall["placeables"] if p["id"] == "wall_lamp_01")
        wall["placement_support"]["auto_build_supported"] = True
        wall["placement_support"]["unsupported_reason"] = None
        with self.assertRaises(CatalogFormatError) as ctx3:
            validate_catalog(bad_wall)
        self.assertEqual(ctx3.exception.exit_code, 2)

        # Negative case 4: bool True in bounds_by_deg must NOT pass as int 1
        bad_bool = copy.deepcopy(catalog)
        b4 = next(p for p in bad_bool["placeables"] if p["id"] == "furn_bench_2x1x1")
        b4["rotation"]["bounds_by_deg"]["90"]["width"] = True
        with self.assertRaises(CatalogFormatError) as ctx4:
            validate_catalog(bad_bool)
        self.assertEqual(ctx4.exception.exit_code, 2)

    def test_source_and_verification_permission_cross_matrix(self) -> None:
        """Enum-only ground_standard + 4_way cannot bypass source/verification permission evidence."""
        catalog = json.loads(SAMPLE_CATALOG_PATH.read_text(encoding="utf-8"))

        # Original sample must not claim hardware_l4
        bad_sample_l4 = copy.deepcopy(catalog)
        bad_sample_l4["placeables"][0]["verification"]["level"] = "hardware_l4"
        with self.assertRaises(CatalogFormatError) as ctx_l4:
            validate_catalog(bad_sample_l4)
        self.assertEqual(ctx_l4.exception.exit_code, 2)

        # Original sample with unverified cannot enable auto_build
        bad_sample_unv = copy.deepcopy(catalog)
        bad_sample_unv["placeables"][0]["verification"]["level"] = "unverified"
        with self.assertRaises(CatalogFormatError) as ctx_unv:
            validate_catalog(bad_sample_unv)
        self.assertEqual(ctx_unv.exception.exit_code, 2)

        # Synthetic fixture can NEVER enable auto_build regardless of verification level
        for ver_level in ("upstream_static", "unverified", "sample_declared", "hardware_l4"):
            with self.subTest(kind="synthetic_fixture", ver_level=ver_level):
                syn = copy.deepcopy(catalog)
                syn["sources"][0]["kind"] = "synthetic_fixture"
                for p in syn["placeables"]:
                    p["verification"]["level"] = "upstream_static"
                    p["placement_support"] = {
                        "auto_build_supported": False,
                        "install_type": "unknown",
                        "unsupported_reason": "unverified",
                    }
                target = syn["placeables"][0]
                target["rotation"] = compute_rotation(target["dimensions"], "4_way")
                target["verification"]["level"] = ver_level
                target["placement_support"] = {
                    "auto_build_supported": True,
                    "install_type": "ground_standard",
                    "unsupported_reason": None,
                }
                with self.assertRaises(CatalogFormatError) as ctx_syn:
                    validate_catalog(syn)
                self.assertEqual(ctx_syn.exception.exit_code, 2)

        # upstream_pinned rejects upstream_static/unverified/sample_declared, accepts hardware_l4
        # (using consistent upstream_pinned metadata)
        for ver_level, should_pass in (
            ("upstream_static", False),
            ("unverified", False),
            ("sample_declared", False),
            ("hardware_l4", True),
        ):
            with self.subTest(kind="upstream_pinned", ver_level=ver_level):
                up = copy.deepcopy(catalog)
                up["sources"][0].update(
                    {
                        "source_id": "xzonn_pokopia_db",
                        "license": "GPL-3.0-only",
                        "kind": "upstream_pinned",
                        "upstream_repo": "Xzonn/PokemonPokopiaDatabase",
                        "upstream_commit": "63e362cb",
                    }
                )
                for bucket in ("placeables", "items", "recipes"):
                    for entry in up[bucket]:
                        entry["provenance"]["source_id"] = "xzonn_pokopia_db"
                        entry["provenance"]["license"] = "GPL-3.0-only"
                for p in up["placeables"]:
                    p["verification"]["level"] = "upstream_static"
                    p["placement_support"] = {
                        "auto_build_supported": False,
                        "install_type": "unknown",
                        "unsupported_reason": "unverified",
                    }
                target = up["placeables"][0]
                target["rotation"] = compute_rotation(target["dimensions"], "4_way")
                target["verification"]["level"] = ver_level
                target["placement_support"] = {
                    "auto_build_supported": True,
                    "install_type": "ground_standard",
                    "unsupported_reason": None,
                }
                if should_pass:
                    rep = validate_catalog(up)
                    self.assertEqual(rep.summary["auto_build_supported_placeables"], 1)
                else:
                    with self.assertRaises(CatalogFormatError) as ctx_up:
                        validate_catalog(up)
                    self.assertEqual(ctx_up.exception.exit_code, 2)


if __name__ == "__main__":
    unittest.main()
