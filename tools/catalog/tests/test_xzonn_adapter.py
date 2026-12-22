"""Xzonn TSV adapter tests: excluded column zero-leak, conservative mapping, pinned integrity."""

from __future__ import annotations

import contextlib
import hashlib
import io
import json
from pathlib import Path
import shutil
import sys
import tempfile
import unittest
from unittest import mock

TOOLS_CATALOG_DIR = Path(__file__).resolve().parents[1]
if str(TOOLS_CATALOG_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_CATALOG_DIR))

import cli  # noqa: E402
from pokoloom_catalog import sources  # noqa: E402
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


def _sha256_lf(path: Path) -> str:
    text = path.read_bytes().decode("utf-8-sig").replace("\r\n", "\n").replace("\r", "\n")
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


class TestXzonnAdapter(unittest.TestCase):
    def test_only_empty_tsv_lines_are_skipped(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            src = Path(tmp) / "src"
            shutil.copytree(XZONN_FIXTURE_DIR, src)
            out, report = Path(tmp) / "catalog.json", Path(tmp) / "report.json"
            args = ["build", "--adapter", "xzonn_tsv", "--xzonn-mode", "fixture",
                    "--input", str(src), "--output", str(out), "--report", str(report)]
            self.assertEqual(cli.main(args), 0)
            original = out.read_bytes(), report.read_bytes()
            for name, idx in (("item-recipe.txt", 2), ("item.txt", 1),
                              ("item-placement.txt", 1), ("item-search.txt", 1)):
                path = src / name
                lines = path.read_text("utf-8").splitlines()
                tabs = lines[0].count("\t")
                # In particular, replace recipe line 3 with exactly four tabs.
                for gap in (0, 2):
                    for row in ("\t" * tabs if tabs else " ", "\t" * (tabs + 1), "  "):
                        with self.subTest(name=name, gap=gap, row=row):
                            changed = lines[:idx] + [""] * gap + [row] + lines[idx + 1:]
                            path.write_text("\n".join(changed), "utf-8")
                            err = io.StringIO()
                            with contextlib.redirect_stderr(err):
                                self.assertEqual(cli.main(args), 2)
                            self.assertIn(f"{name} line {idx + gap + 1}", err.getvalue())
                            self.assertEqual((out.read_bytes(), report.read_bytes()), original)
                path.write_text("\n\n" + "\n\n".join(lines) + "\n", "utf-8")
                self.assertEqual(cli.main(args), 0)
                self.assertEqual((out.read_bytes(), report.read_bytes()), original)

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

            for bucket in ("placeables", "items", "recipes"):
                for entry in catalog[bucket]:
                    self.assertEqual(entry["unknown_fields"], {})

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

            p9003 = next(p for p in catalog["placeables"] if p["id"] == "9003")
            self.assertEqual(p9003["placement_support"]["install_type"], "multi_part_set")
            self.assertFalse(p9003["placement_support"]["auto_build_supported"])
            self.assertFalse(p9003["searchable"])

            recipe_ids = {r["id"] for r in catalog["recipes"]}
            self.assertIn("craft:9001:no_10", recipe_ids)
            self.assertIn("print_3d:9001:idx_1", recipe_ids)
            self.assertIn("cook:9011:no_10", recipe_ids)
            self.assertIn("cook:9011:no_11", recipe_ids)

    def test_standalone_validate_rejects_excluded_unknown_fields_without_echoing_values(self) -> None:
        """Standalone validate must exit 3 when Xzonn/fixture entries smuggle excluded fields
        into unknown_fields across placeables, items, or recipes, and must NOT echo cell values.
        """
        secret_value = "TOP_SECRET_EXCLUDED_STORY_VALUE_DO_NOT_ECHO"
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            base_out = tmp_path / "base.json"
            self.assertEqual(
                cli.main(
                    [
                        "build",
                        "--adapter",
                        "xzonn_tsv",
                        "--xzonn-mode",
                        "fixture",
                        "--input",
                        str(XZONN_FIXTURE_DIR),
                        "--output",
                        str(base_out),
                    ]
                ),
                0,
            )
            base_data = json.loads(base_out.read_text(encoding="utf-8"))

            for bucket in ("placeables", "items", "recipes"):
                for col in XZONN_ITEM_EXCLUDED_COLUMNS:
                    with self.subTest(bucket=bucket, col=col):
                        mutated = json.loads(json.dumps(base_data))
                        mutated[bucket][0]["unknown_fields"] = {col: secret_value}
                        bad_path = tmp_path / f"bad_{bucket}.json"
                        bad_path.write_text(json.dumps(mutated, ensure_ascii=False), encoding="utf-8")

                        stderr_buf = io.StringIO()
                        with contextlib.redirect_stderr(stderr_buf):
                            code = cli.main(["validate", "--input", str(bad_path)])
                        self.assertEqual(code, 3)
                        self.assertNotIn(secret_value, stderr_buf.getvalue())

    def test_unexpected_column_rejected_without_overwriting(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            src_dir = tmp_path / "src"
            shutil.copytree(XZONN_FIXTURE_DIR, src_dir)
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

    def test_pinned_integrity_all_four_tables_with_synthetic_baseline(self) -> None:
        """Inject an independent in-memory synthetic 4-table baseline (without modifying
        production constants), verify positive control passes, then mutate each of the 4 tables
        individually (8 mutations total) and assert exact target table, reason, exit 2, and
        preserved old output bytes.
        """
        old_bytes = b'{"existing":"valid-catalog"}\n'
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            base_dir = tmp_path / "baseline_src"
            shutil.copytree(XZONN_FIXTURE_DIR, base_dir)

            synthetic_baselines = {
                "item.txt": {"sha256": _sha256_lf(base_dir / "item.txt"), "record_count": 5},
                "item-placement.txt": {
                    "sha256": _sha256_lf(base_dir / "item-placement.txt"),
                    "record_count": 3,
                },
                "item-recipe.txt": {
                    "sha256": _sha256_lf(base_dir / "item-recipe.txt"),
                    "record_count": 4,
                },
                "item-search.txt": {
                    "sha256": _sha256_lf(base_dir / "item-search.txt"),
                    "record_count": 1,
                    "distinct_ids": 1,
                },
            }

            with mock.patch.dict(sources.PINNED_XZONN_BASELINES, synthetic_baselines, clear=True):
                # Positive control: untouched baseline passes pinned mode
                pos_out = tmp_path / "pos_out.json"
                self.assertEqual(
                    cli.main(
                        [
                            "build",
                            "--adapter",
                            "xzonn_tsv",
                            "--xzonn-mode",
                            "pinned",
                            "--input",
                            str(base_dir),
                            "--output",
                            str(pos_out),
                        ]
                    ),
                    0,
                )

                mutations: list[tuple[str, str, str, object]] = [
                    (
                        "item_truncate",
                        "item.txt",
                        "records",
                        lambda d: (d / "item.txt").write_text(
                            "\n".join((d / "item.txt").read_text("utf-8").splitlines()[:-1]) + "\n",
                            "utf-8",
                        ),
                    ),
                    (
                        "item_sha_tamper",
                        "item.txt",
                        "SHA-256",
                        lambda d: (d / "item.txt").write_text(
                            (d / "item.txt").read_text("utf-8").replace("测试砖块", "篡改砖块", 1),
                            "utf-8",
                        ),
                    ),
                    (
                        "placement_truncate",
                        "item-placement.txt",
                        "records",
                        lambda d: (d / "item-placement.txt").write_text(
                            "\n".join((d / "item-placement.txt").read_text("utf-8").splitlines()[:-1])
                            + "\n",
                            "utf-8",
                        ),
                    ),
                    (
                        "placement_sha_tamper",
                        "item-placement.txt",
                        "SHA-256",
                        lambda d: (d / "item-placement.txt").write_text(
                            (d / "item-placement.txt")
                            .read_text("utf-8")
                            .replace("9001\t1×1×1\t1\t1|2\t1\t0", "9001\t1×1×1\t1\t1|2\t1\t1", 1),
                            "utf-8",
                        ),
                    ),
                    (
                        "recipe_truncate_last",
                        "item-recipe.txt",
                        "records",
                        lambda d: (d / "item-recipe.txt").write_text(
                            "\n".join((d / "item-recipe.txt").read_text("utf-8").splitlines()[:-1])
                            + "\n",
                            "utf-8",
                        ),
                    ),
                    (
                        "recipe_header_only",
                        "item-recipe.txt",
                        "records",
                        lambda d: (d / "item-recipe.txt").write_text(
                            (d / "item-recipe.txt").read_text("utf-8").splitlines()[0] + "\n",
                            "utf-8",
                        ),
                    ),
                    (
                        "recipe_sha_tamper",
                        "item-recipe.txt",
                        "SHA-256",
                        lambda d: (d / "item-recipe.txt").write_text(
                            (d / "item-recipe.txt")
                            .read_text("utf-8")
                            .replace("9001\t0\t10\t10\t9010,2", "9001\t0\t10\t10\t9010,3", 1),
                            "utf-8",
                        ),
                    ),
                    (
                        "search_mixed_ids",
                        "item-search.txt",
                        "SHA-256",
                        lambda d: (d / "item-search.txt").write_text(
                            "不可搜索的方块\n9001|9003\n",
                            "utf-8",
                        ),
                    ),
                ]

                for case_name, target_file, expected_reason, mutate_fn in mutations:
                    with self.subTest(case=case_name, target=target_file):
                        case_dir = tmp_path / case_name
                        shutil.copytree(base_dir, case_dir)
                        mutate_fn(case_dir)
                        out_path = tmp_path / f"{case_name}.json"
                        out_path.write_bytes(old_bytes)

                        stderr_buf = io.StringIO()
                        with contextlib.redirect_stderr(stderr_buf):
                            code = cli.main(
                                [
                                    "build",
                                    "--adapter",
                                    "xzonn_tsv",
                                    "--xzonn-mode",
                                    "pinned",
                                    "--input",
                                    str(case_dir),
                                    "--output",
                                    str(out_path),
                                ]
                            )
                        err_msg = stderr_buf.getvalue()
                        self.assertEqual(code, 2, msg=err_msg)
                        self.assertIn(target_file, err_msg)
                        self.assertIn(expected_reason, err_msg)
                        self.assertEqual(out_path.read_bytes(), old_bytes)

            # Production baseline remains intact and cannot be bypassed by self-reported manifest
            self.assertEqual(PINNED_XZONN_BASELINES["item.txt"]["record_count"], 3919)
            self.assertEqual(PINNED_XZONN_BASELINES["item-recipe.txt"]["record_count"], 2569)
            s_self = tmp_path / "self_reported"
            shutil.copytree(XZONN_FIXTURE_DIR, s_self)
            (s_self / "source.json").write_text(
                json.dumps({"upstream_commit": "63e362cb", "skip_baseline": True}),
                encoding="utf-8",
            )
            out_self = tmp_path / "out_self.json"
            out_self.write_bytes(old_bytes)
            self.assertEqual(
                cli.main(
                    [
                        "build",
                        "--adapter",
                        "xzonn_tsv",
                        "--xzonn-mode",
                        "pinned",
                        "--input",
                        str(s_self),
                        "--output",
                        str(out_self),
                    ]
                ),
                2,
            )
            self.assertEqual(out_self.read_bytes(), old_bytes)


if __name__ == "__main__":
    unittest.main()
