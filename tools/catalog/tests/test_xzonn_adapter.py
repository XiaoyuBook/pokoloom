"""Xzonn TSV adapter tests: excluded column zero-leak, conservative mapping, pinned integrity."""

from __future__ import annotations

import json
from pathlib import Path
import shutil
import sys
import tempfile
import unittest

TOOLS_CATALOG_DIR = Path(__file__).resolve().parents[1]
if str(TOOLS_CATALOG_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_CATALOG_DIR))

import cli  # noqa: E402
from pokoloom_catalog.sources import (  # noqa: E402
    PINNED_XZONN_BASELINES,
    XZONN_ITEM_EXCLUDED_COLUMNS,
)

XZONN_FIXTURE_DIR = TOOLS_CATALOG_DIR / "samples" / "xzonn_fixture"
SENTINEL_PREFIXES = (
    "SENTINEL_ICON_",
    "SENTINEL_DESC_",
    "SENTINEL_OBTAIN_",
    "SENTINEL_PRICE_",
    "SENTINEL_FAV_",
)


class TestXzonnAdapter(unittest.TestCase):
    def test_fixture_excluded_columns_zero_leak_and_conservative_mapping(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            out_path = tmp_path / "catalog.json"
            rep_path = tmp_path / "report.json"

            code = cli.main(
                [
                    "build",
                    "--adapter",
                    "xzonn_tsv",
                    "--xzonn-mode",
                    "fixture",
                    "--input",
                    str(XZONN_FIXTURE_DIR),
                    "--output",
                    str(out_path),
                    "--report",
                    str(rep_path),
                ]
            )
            self.assertEqual(code, 0)

            cat_text = out_path.read_text(encoding="utf-8")
            rep_text = rep_path.read_text(encoding="utf-8")

            # Assert none of the 5 excluded column sentinel values leak into catalog or report
            for sentinel in SENTINEL_PREFIXES:
                self.assertNotIn(sentinel, cat_text)
                self.assertNotIn(sentinel, rep_text)

            catalog = json.loads(cat_text)
            report = json.loads(rep_text)

            self.assertEqual(catalog["sources"][0]["kind"], "synthetic_fixture")
            self.assertEqual(
                report["adapter"]["excluded_columns"],
                {col: 5 for col in XZONN_ITEM_EXCLUDED_COLUMNS},
            )

            # unknown_fields must always be {} for Xzonn adapter
            for bucket in ("placeables", "items", "recipes"):
                for entry in catalog[bucket]:
                    self.assertEqual(entry["unknown_fields"], {})

            # Non-square (2x1x1) non-set item 9002 with empty category -> Fail-Closed conservative
            p9002 = next(p for p in catalog["placeables"] if p["id"] == "9002")
            self.assertIsNone(p9002["category"])
            self.assertEqual(p9002["rotation"]["mode"], "unknown")
            self.assertIsNone(p9002["rotation"]["allowed_rotations"])
            self.assertEqual(
                p9002["rotation"]["bounds_by_deg"]["90"],
                {"width": 1, "height": 1, "depth": 2},
            )
            self.assertEqual(p9002["placement_support"]["install_type"], "unknown")
            self.assertFalse(p9002["placement_support"]["auto_build_supported"])
            self.assertTrue(p9002["linking"]["adjustable"])

            # Set item 9003 -> multi_part_set, disabled auto-build, unsearchable
            p9003 = next(p for p in catalog["placeables"] if p["id"] == "9003")
            self.assertEqual(p9003["placement_support"]["install_type"], "multi_part_set")
            self.assertFalse(p9003["placement_support"]["auto_build_supported"])
            self.assertFalse(p9003["searchable"])

            # Cross-method duplicate recipe no (10) and empty recipe no -> unique canonical IDs
            recipe_ids = {r["id"] for r in catalog["recipes"]}
            self.assertIn("craft:9001:no_10", recipe_ids)
            self.assertIn("print_3d:9001:idx_1", recipe_ids)
            self.assertIn("cook:9011:no_10", recipe_ids)
            self.assertIn("cook:9011:no_11", recipe_ids)

    def test_unexpected_column_rejected_without_overwriting(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            src_dir = tmp_path / "src"
            shutil.copytree(XZONN_FIXTURE_DIR, src_dir)
            # Append an unexpected column to item.txt
            item_txt = src_dir / "item.txt"
            lines = item_txt.read_text(encoding="utf-8").splitlines()
            lines[0] += "\t意外新列"
            for i in range(1, len(lines)):
                lines[i] += "\tval"
            item_txt.write_text("\n".join(lines) + "\n", encoding="utf-8")

            out_path = tmp_path / "catalog.json"
            old_bytes = b'{"sentinel":"keep-existing"}\n'
            out_path.write_bytes(old_bytes)

            code = cli.main(
                [
                    "build",
                    "--adapter",
                    "xzonn_tsv",
                    "--xzonn-mode",
                    "fixture",
                    "--input",
                    str(src_dir),
                    "--output",
                    str(out_path),
                ]
            )
            self.assertEqual(code, 2)
            self.assertEqual(out_path.read_bytes(), old_bytes)

    def test_pinned_integrity_counterexamples_preserve_existing_output(self) -> None:
        """All 5 pinned-mode integrity counterexamples must fail with exit 2 and preserve old bytes:
        1) Truncated last recipe row
        2) Header-only recipe table (0 rows)
        3) Mismatched version in one of the 4 tables
        4) Same record count with single-field content mutation (SHA-256 mismatch)
        5) Self-reported version/manifest file in input dir cannot bypass tool-side baseline
        """
        old_bytes = b'{"existing":"valid-catalog"}\n'

        def run_pinned_and_assert_rejected(src_dir: Path, out_path: Path) -> None:
            out_path.write_bytes(old_bytes)
            code = cli.main(
                [
                    "build",
                    "--adapter",
                    "xzonn_tsv",
                    "--xzonn-mode",
                    "pinned",
                    "--input",
                    str(src_dir),
                    "--output",
                    str(out_path),
                ]
            )
            self.assertEqual(code, 2)
            self.assertEqual(out_path.read_bytes(), old_bytes)

        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)

            # 1) Truncated last recipe row (on fixture copy)
            s1 = tmp_path / "case1_trunc"
            shutil.copytree(XZONN_FIXTURE_DIR, s1)
            r_lines = (s1 / "item-recipe.txt").read_text(encoding="utf-8").splitlines()
            (s1 / "item-recipe.txt").write_text("\n".join(r_lines[:-1]) + "\n", encoding="utf-8")
            run_pinned_and_assert_rejected(s1, tmp_path / "out1.json")

            # 2) Header-only recipe table (0 rows)
            s2 = tmp_path / "case2_header_only"
            shutil.copytree(XZONN_FIXTURE_DIR, s2)
            (s2 / "item-recipe.txt").write_text(r_lines[0] + "\n", encoding="utf-8")
            run_pinned_and_assert_rejected(s2, tmp_path / "out2.json")

            # 3) Mismatched version in one table (item-search.txt modified)
            s3 = tmp_path / "case3_mixed"
            shutil.copytree(XZONN_FIXTURE_DIR, s3)
            (s3 / "item-search.txt").write_text("不可搜索的方块\n9001|9002\n", encoding="utf-8")
            run_pinned_and_assert_rejected(s3, tmp_path / "out3.json")

            # 4) Exact record counts matching pinned baseline, but mutated content -> SHA-256 mismatch
            s4 = tmp_path / "case4_same_count_tampered"
            s4.mkdir()
            item_rows = ["编号\t中文名\t日文名\t英文名\t图标\t分类\t标签\t获得方式\t交易价值\t喜欢的类别\t图鉴说明"]
            for i in range(1, PINNED_XZONN_BASELINES["item.txt"]["record_count"] + 1):
                item_rows.append(f"{i}\t物品{i}\tja{i}\ten{i}\t\t方块\t\t\t\t\t")
            (s4 / "item.txt").write_text("\n".join(item_rows) + "\n", encoding="utf-8")

            place_rows = ["道具\t尺寸\t占地\t上色\t彩绘\t拼接"]
            for i in range(1, PINNED_XZONN_BASELINES["item-placement.txt"]["record_count"] + 1):
                place_rows.append(f"{i}\t1×1×1\t1\t\t\t0")
            (s4 / "item-placement.txt").write_text("\n".join(place_rows) + "\n", encoding="utf-8")

            rec_rows = ["道具编号\t方式\t配方编号\t产出数量\t材料"]
            for i in range(1, PINNED_XZONN_BASELINES["item-recipe.txt"]["record_count"] + 1):
                rec_rows.append(f"1\t0\t{i}\t1\t2,1")
            (s4 / "item-recipe.txt").write_text("\n".join(rec_rows) + "\n", encoding="utf-8")

            search_ids = "|".join(
                str(i) for i in range(1, PINNED_XZONN_BASELINES["item-search.txt"]["distinct_ids"] + 1)
            )
            (s4 / "item-search.txt").write_text(f"不可搜索的方块\n{search_ids}\n", encoding="utf-8")
            run_pinned_and_assert_rejected(s4, tmp_path / "out4.json")

            # 5) Self-reported version manifest in input dir cannot bypass tool-side baseline
            s5 = tmp_path / "case5_self_reported"
            shutil.copytree(XZONN_FIXTURE_DIR, s5)
            (s5 / "source.json").write_text(
                json.dumps({"upstream_commit": "63e362cb", "skip_baseline": True}),
                encoding="utf-8",
            )
            run_pinned_and_assert_rejected(s5, tmp_path / "out5.json")


if __name__ == "__main__":
    unittest.main()
