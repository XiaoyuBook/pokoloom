"""End-to-end determinism, strict CSV, schema alignment, compliance, and no-overwrite regression tests."""

from __future__ import annotations

import copy
import json
import os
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

SAMPLE_SOURCE_DIR = TOOLS_CATALOG_DIR / "samples" / "sample_source"
SAMPLE_CATALOG_PATH = TOOLS_CATALOG_DIR / "samples" / "catalog.sample.json"


class TestCatalogPipeline(unittest.TestCase):
    def test_determinism_lf_and_reference_sample_match(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            out1 = tmp_path / "run1.json"
            out2 = tmp_path / "run2.json"
            rep1 = tmp_path / "rep1.json"

            self.assertEqual(
                cli.main(
                    [
                        "build",
                        "--adapter",
                        "local_csv",
                        "--input",
                        str(SAMPLE_SOURCE_DIR),
                        "--output",
                        str(out1),
                        "--report",
                        str(rep1),
                    ]
                ),
                0,
            )
            self.assertEqual(
                cli.main(
                    [
                        "build",
                        "--adapter",
                        "local_csv",
                        "--input",
                        str(SAMPLE_SOURCE_DIR),
                        "--output",
                        str(out2),
                    ]
                ),
                0,
            )

            b1 = out1.read_bytes()
            b2 = out2.read_bytes()
            ref = SAMPLE_CATALOG_PATH.read_bytes()
            # Two fresh builds are byte-identical and strictly LF
            self.assertEqual(b1, b2)
            self.assertNotIn(b"\r\n", b1)
            # Normalize checked-out reference only (in case core.autocrlf=true without filters)
            self.assertEqual(b1, ref.replace(b"\r\n", b"\n"))

            self.assertEqual(cli.main(["validate", "--input", str(out1)]), 0)
            report = json.loads(rep1.read_text(encoding="utf-8"))
            self.assertEqual(
                report["warning_counts"],
                {
                    "DUPLICATE_NAME": 1,
                    "MISSING_TRANSLATION": 2,
                    "NO_RECIPE": 3,
                    "RECIPE_CYCLE_DETECTED": 2,
                    "WILDCARD_INGREDIENT": 1,
                },
            )

    def test_missing_source_path_conflicts_and_report_dir_failure_preserve_old_catalog(self) -> None:
        old_bytes = b'{"keep":"me"}\n'
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            out_path = tmp_path / "catalog.json"
            out_path.write_bytes(old_bytes)

            # Missing input directory -> exit 1
            self.assertEqual(
                cli.main(
                    [
                        "build",
                        "--adapter",
                        "local_csv",
                        "--input",
                        str(tmp_path / "does_not_exist"),
                        "--output",
                        str(out_path),
                    ]
                ),
                1,
            )
            self.assertEqual(out_path.read_bytes(), old_bytes)

            # --report conflicts with --output -> exit 1
            self.assertEqual(
                cli.main(
                    [
                        "build",
                        "--adapter",
                        "local_csv",
                        "--input",
                        str(SAMPLE_SOURCE_DIR),
                        "--output",
                        str(out_path),
                        "--report",
                        str(out_path),
                    ]
                ),
                1,
            )
            self.assertEqual(out_path.read_bytes(), old_bytes)

            # --report points to an existing directory -> exit 1, old catalog untouched, no temp leftovers
            rep_dir = tmp_path / "existing_dir"
            rep_dir.mkdir()
            self.assertEqual(
                cli.main(
                    [
                        "build",
                        "--adapter",
                        "local_csv",
                        "--input",
                        str(SAMPLE_SOURCE_DIR),
                        "--output",
                        str(out_path),
                        "--report",
                        str(rep_dir),
                    ]
                ),
                1,
            )
            self.assertEqual(out_path.read_bytes(), old_bytes)
            self.assertEqual([p.name for p in tmp_path.glob("*.tmp")], [])

            # Simulated os.replace failure when committing --report -> exit 1, old catalog untouched, temp cleaned
            real_replace = os.replace
            rep_file = tmp_path / "rep_fail.json"

            def fail_on_report(src, dst):
                if Path(dst).resolve() == rep_file.resolve():
                    raise PermissionError("simulated report commit failure")
                return real_replace(src, dst)

            with mock.patch("pokoloom_catalog.builder.os.replace", side_effect=fail_on_report):
                self.assertEqual(
                    cli.main(
                        [
                            "build",
                            "--adapter",
                            "local_csv",
                            "--input",
                            str(SAMPLE_SOURCE_DIR),
                            "--output",
                            str(out_path),
                            "--report",
                            str(rep_file),
                        ]
                    ),
                    1,
                )
            self.assertEqual(out_path.read_bytes(), old_bytes)
            self.assertEqual([p.name for p in tmp_path.glob("*.tmp")], [])

            # --output conflicts with an input file -> exit 1
            src_copy = tmp_path / "src_copy"
            shutil.copytree(SAMPLE_SOURCE_DIR, src_copy)
            target_in = src_copy / "source.json"
            orig_in = target_in.read_bytes()
            self.assertEqual(
                cli.main(
                    [
                        "build",
                        "--adapter",
                        "local_csv",
                        "--input",
                        str(src_copy),
                        "--output",
                        str(target_in),
                    ]
                ),
                1,
            )
            self.assertEqual(target_in.read_bytes(), orig_in)

    def test_csv_corruption_spoofing_and_format_errors_exit_2_without_overwrite(self) -> None:
        old_bytes = b'{"keep":"old"}\n'

        def run_bad_source(mutate_fn, extra_args: list[str] | None = None) -> None:
            with tempfile.TemporaryDirectory() as tmp:
                tmp_path = Path(tmp)
                src = tmp_path / "src"
                shutil.copytree(SAMPLE_SOURCE_DIR, src)
                mutate_fn(src)
                out_path = tmp_path / "catalog.json"
                out_path.write_bytes(old_bytes)
                args = [
                    "build",
                    "--adapter",
                    "local_csv",
                    "--input",
                    str(src),
                    "--output",
                    str(out_path),
                ] + (extra_args or [])
                code = cli.main(args)
                self.assertEqual(code, 2)
                self.assertEqual(out_path.read_bytes(), old_bytes)

        # Counterexample 1a: deleted closing quote on last line of recipes.csv
        def unclosed_quote(src: Path) -> None:
            p = src / "recipes.csv"
            txt = p.read_text(encoding="utf-8").rstrip("\n")
            assert txt.endswith('"')
            p.write_text(txt[:-1] + "\n", encoding="utf-8")

        run_bad_source(unclosed_quote)

        # Counterexample 1b: real newline inside quoted ingredient ("mat_stone,2\n3")
        def embedded_newline(src: Path) -> None:
            p = src / "recipes.csv"
            p.write_text(
                p.read_text(encoding="utf-8").replace('"mat_stone,2"', '"mat_stone,2\n3"', 1),
                encoding="utf-8",
            )

        run_bad_source(embedded_newline)

        # Counterexample 2: local_csv spoofing upstream_pinned / xzonn_pokopia_db identity
        def spoof_upstream_pinned(src: Path) -> None:
            p = src / "source.json"
            m = json.loads(p.read_text(encoding="utf-8"))
            m.update(
                {
                    "kind": "upstream_pinned",
                    "source_id": "xzonn_pokopia_db",
                    "upstream_repo": "Xzonn/PokemonPokopiaDatabase",
                    "upstream_commit": "63e362cb",
                    "license": "GPL-3.0-only",
                }
            )
            p.write_text(json.dumps(m, ensure_ascii=False), encoding="utf-8")

        run_bad_source(spoof_upstream_pinned)

        # Counterexample 3a: --catalog-id violating Schema regex
        run_bad_source(lambda _src: None, extra_args=["--catalog-id", "BAD ID"])

        # Counterexample 3b: bare NaN in source.json notes
        def bare_nan_notes(src: Path) -> None:
            p = src / "source.json"
            txt = p.read_text(encoding="utf-8")
            p.write_text(txt.replace('"notes":', '"notes": NaN, "x_drop":').replace(', "x_drop": "Original synthetic sample covering geometry, rotation, batch BOM, cycles, wildcard ingredients, and warning boundaries."', ""), encoding="utf-8")

        run_bad_source(bare_nan_notes)

        # Duplicate header column
        def dup_header(src: Path) -> None:
            p = src / "items.csv"
            lines = p.read_text(encoding="utf-8").splitlines()
            lines[0] = lines[0].replace("name_en", "name_zh")
            p.write_text("\n".join(lines) + "\n", encoding="utf-8")

        run_bad_source(dup_header)

        # Row column count mismatch
        def bad_col_count(src: Path) -> None:
            p = src / "items.csv"
            p.write_text(p.read_text(encoding="utf-8") + "extra,too,few\n", encoding="utf-8")

        run_bad_source(bad_col_count)

        # Invalid dimensions
        def bad_dims(src: Path) -> None:
            p = src / "placeables.csv"
            p.write_text(p.read_text(encoding="utf-8").replace("1×1×1", "0×1×1", 1), encoding="utf-8")

        run_bad_source(bad_dims)

        # Duplicate global ID across placeables and items
        def dup_id(src: Path) -> None:
            p = src / "items.csv"
            p.write_text(
                p.read_text(encoding="utf-8").replace("mat_stone,S1001", "blk_brick,S9999", 1),
                encoding="utf-8",
            )

        run_bad_source(dup_id)

        # Dangling recipe ingredient
        def dangling_ref(src: Path) -> None:
            p = src / "recipes.csv"
            p.write_text(
                p.read_text(encoding="utf-8").replace("mat_stone,2", "nonexistent_item,2", 1),
                encoding="utf-8",
            )

        run_bad_source(dangling_ref)

        # Duplicate JSON key in source.json
        def dup_json_key(src: Path) -> None:
            (src / "source.json").write_text(
                '{"catalog_id":"a","catalog_id":"b","catalog_version":"1","source_id":"s","name":"n","license":"GPL-3.0-or-later","kind":"original_sample"}',
                encoding="utf-8",
            )

        run_bad_source(dup_json_key)

    def test_validate_schema_alignment_counterexamples_exit_2(self) -> None:
        """All schema-alignment mutations (missing key, extra key, bool width, unhashable recipe_ids)
        must exit 2 cleanly without uncaught TypeError/traceback.
        """
        base = json.loads(SAMPLE_CATALOG_PATH.read_text(encoding="utf-8"))
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)

            cases = []

            # Missing required key items[0].tags
            c_missing = copy.deepcopy(base)
            del c_missing["items"][0]["tags"]
            cases.append(("missing_tags", c_missing))

            # Extra key items[0].description
            c_extra = copy.deepcopy(base)
            c_extra["items"][0]["description"] = "unexpected"
            cases.append(("extra_description", c_extra))

            # Boolean True in bounds_by_deg width
            c_bool = copy.deepcopy(base)
            c_bool["placeables"][0]["rotation"]["bounds_by_deg"]["90"]["width"] = True
            cases.append(("bool_bounds_width", c_bool))

            # Unhashable dict inside recipe_ids (must NOT raise uncaught TypeError)
            c_unhashable = copy.deepcopy(base)
            c_unhashable["items"][0]["recipe_ids"] = [{}]
            cases.append(("unhashable_recipe_ids", c_unhashable))

            for name, payload in cases:
                with self.subTest(case=name):
                    p = tmp_path / f"{name}.json"
                    p.write_text(json.dumps(payload, ensure_ascii=False), encoding="utf-8")
                    self.assertEqual(cli.main(["validate", "--input", str(p)]), 2)

    def test_redline_compliance_violations_exit_3_without_overwrite(self) -> None:
        old_bytes = b'{"keep":"safe"}\n'
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)

            # URL in item name -> exit 3
            src_url = tmp_path / "src_url"
            shutil.copytree(SAMPLE_SOURCE_DIR, src_url)
            p_items = src_url / "items.csv"
            p_items.write_text(
                p_items.read_text(encoding="utf-8").replace("Stone", "https://example.com/stone.png", 1),
                encoding="utf-8",
            )
            out1 = tmp_path / "out1.json"
            out1.write_bytes(old_bytes)
            self.assertEqual(
                cli.main(
                    [
                        "build",
                        "--adapter",
                        "local_csv",
                        "--input",
                        str(src_url),
                        "--output",
                        str(out1),
                    ]
                ),
                3,
            )
            self.assertEqual(out1.read_bytes(), old_bytes)

            # Invalid asset_key -> exit 3
            src_key = tmp_path / "src_key"
            shutil.copytree(SAMPLE_SOURCE_DIR, src_key)
            p_items2 = src_key / "items.csv"
            p_items2.write_text(
                p_items2.read_text(encoding="utf-8").replace("pokopia:sample/mat_stone", "INVALID KEY!", 1),
                encoding="utf-8",
            )
            out2 = tmp_path / "out2.json"
            out2.write_bytes(old_bytes)
            self.assertEqual(
                cli.main(
                    [
                        "build",
                        "--adapter",
                        "local_csv",
                        "--input",
                        str(src_key),
                        "--output",
                        str(out2),
                    ]
                ),
                3,
            )
            self.assertEqual(out2.read_bytes(), old_bytes)

            # License mismatch during validate -> exit 3
            bad_cat = copy.deepcopy(json.loads(SAMPLE_CATALOG_PATH.read_text(encoding="utf-8")))
            bad_cat["items"][0]["provenance"]["license"] = "MIT"
            bad_path = tmp_path / "bad_lic.json"
            bad_path.write_text(json.dumps(bad_cat), encoding="utf-8")
            self.assertEqual(cli.main(["validate", "--input", str(bad_path)]), 3)


if __name__ == "__main__":
    unittest.main()
