"""End-to-end determinism, strict CSV, schema alignment, compliance, and no-overwrite regression tests."""

from __future__ import annotations

import contextlib
import copy
import io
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

    def test_empty_comma_separated_csv_rows_rejected_across_all_three_tables(self) -> None:
        """Item 01: 9-case matrix (3 tables x {header-1, header, header+1} empty comma fields)
        must all exit 2 and preserve both existing catalog and report bytes.
        """
        old_cat = b'{"existing":"catalog"}\n'
        old_rep = b'{"existing":"report"}\n'
        targets = [
            ("recipes.csv", 1, 5),      # line 2 (bulk brick recipe)
            ("placeables.csv", 6, 24),  # line 7
            ("items.csv", 10, 11),      # line 11
        ]
        for filename, row_idx, col_count in targets:
            for delta in (-1, 0, 1):
                field_count = col_count + delta
                empty_row = "," * (field_count - 1)
                with self.subTest(file=filename, fields=field_count):
                    with tempfile.TemporaryDirectory() as tmp:
                        t = Path(tmp)
                        src = t / "src"
                        shutil.copytree(SAMPLE_SOURCE_DIR, src)
                        p = src / filename
                        lines = p.read_text(encoding="utf-8").splitlines()
                        lines[row_idx] = empty_row
                        p.write_text("\n".join(lines) + "\n", encoding="utf-8")

                        out_path = t / "catalog.json"
                        rep_path = t / "report.json"
                        out_path.write_bytes(old_cat)
                        rep_path.write_bytes(old_rep)

                        code = cli.main(
                            [
                                "build",
                                "--adapter",
                                "local_csv",
                                "--input",
                                str(src),
                                "--output",
                                str(out_path),
                                "--report",
                                str(rep_path),
                            ]
                        )
                        self.assertEqual(code, 2)
                        self.assertEqual(out_path.read_bytes(), old_cat)
                        self.assertEqual(rep_path.read_bytes(), old_rep)

    def test_original_sample_unknown_fields_allowlist_and_contradictory_source_and_coord_bool(self) -> None:
        """Items 02, 03, 05: static allowlist on original_sample unknown_fields (exit 3, no value echo),
        contradictory source identity on validate/bom (exit 2), and coordinate_system.rotations_deg bool (exit 2).
        """
        base = json.loads(SAMPLE_CATALOG_PATH.read_text(encoding="utf-8"))
        secret = "SYNTHETIC_SECRET_VALUE_999"

        with tempfile.TemporaryDirectory() as tmp:
            t = Path(tmp)

            # Item 02: unknown_fields disallowed keys on original_sample across all 3 buckets
            for bucket in ("placeables", "items", "recipes"):
                for bad_key in ("图鉴说明 ", "flavor_text", "https://example.com/icon.png"):
                    with self.subTest(bucket=bucket, bad_key=bad_key):
                        mut = copy.deepcopy(base)
                        mut[bucket][0]["unknown_fields"] = {bad_key: secret}
                        p = t / f"uf_{bucket}.json"
                        p.write_text(json.dumps(mut, ensure_ascii=False), encoding="utf-8")

                        err_v = io.StringIO()
                        with contextlib.redirect_stderr(err_v):
                            cv = cli.main(["validate", "--input", str(p)])
                        self.assertEqual(cv, 3)
                        self.assertNotIn(secret, err_v.getvalue())

                        err_b = io.StringIO()
                        with contextlib.redirect_stderr(err_b):
                            cb = cli.main(["bom", "--input", str(p), "--demand", "blk_brick=1"])
                        self.assertEqual(cb, 3)
                        self.assertNotIn(secret, err_b.getvalue())

            # Item 03: contradictory source identity in existing JSON rejected by validate & bom
            c_repo = copy.deepcopy(base)
            c_repo["sources"][0]["upstream_repo"] = "Xzonn/PokemonPokopiaDatabase"

            c_sid = copy.deepcopy(base)
            c_sid["sources"][0]["source_id"] = "xzonn_pokopia_db"
            for bucket in ("placeables", "items", "recipes"):
                for e in c_sid[bucket]:
                    e["provenance"]["source_id"] = "xzonn_pokopia_db"

            c_null_up = copy.deepcopy(base)
            c_null_up["sources"][0]["kind"] = "upstream_pinned"
            for p_entry in c_null_up["placeables"]:
                if p_entry["placement_support"]["auto_build_supported"]:
                    p_entry["verification"]["level"] = "hardware_l4"

            for cname, payload in (
                ("sample_reserved_repo", c_repo),
                ("sample_reserved_sid", c_sid),
                ("upstream_null_repo_commit", c_null_up),
            ):
                with self.subTest(source_case=cname):
                    p = t / f"{cname}.json"
                    p.write_text(json.dumps(payload, ensure_ascii=False), encoding="utf-8")
                    self.assertEqual(cli.main(["validate", "--input", str(p)]), 2)
                    self.assertEqual(
                        cli.main(["bom", "--input", str(p), "--demand", "blk_brick=1"]), 2
                    )

            # Item 05: coordinate_system.rotations_deg[0] = False rejected by validate & bom
            c_bool_deg = copy.deepcopy(base)
            c_bool_deg["coordinate_system"]["rotations_deg"][0] = False
            p_deg = t / "bool_deg.json"
            p_deg.write_text(json.dumps(c_bool_deg, ensure_ascii=False), encoding="utf-8")
            self.assertEqual(cli.main(["validate", "--input", str(p_deg)]), 2)
            self.assertEqual(
                cli.main(["bom", "--input", str(p_deg), "--demand", "blk_brick=1"]), 2
            )

    def test_fsync_and_write_interruptions_leave_no_temp_files(self) -> None:
        """Item 04: os.fsync failure on 1st or 2nd call in build --report and in validate --report
        must exit 1, preserve old catalog bytes, and leave zero *.tmp files behind.
        """
        old_cat = b'{"keep":"safe"}\n'
        real_fsync = os.fsync

        # Fail on 1st fsync (report staging) and 2nd fsync (catalog staging)
        for fail_at in (1, 2):
            with self.subTest(phase="build", fail_at=fail_at):
                with tempfile.TemporaryDirectory() as tmp:
                    d = Path(tmp)
                    out_p = d / "catalog.json"
                    rep_p = d / "report.json"
                    out_p.write_bytes(old_cat)
                    calls = {"n": 0}

                    def flaky_fsync(fd):
                        calls["n"] += 1
                        if calls["n"] == fail_at:
                            raise OSError("simulated fsync failure")
                        return real_fsync(fd)

                    with mock.patch("pokoloom_catalog.builder.os.fsync", side_effect=flaky_fsync):
                        code = cli.main(
                            [
                                "build",
                                "--adapter",
                                "local_csv",
                                "--input",
                                str(SAMPLE_SOURCE_DIR),
                                "--output",
                                str(out_p),
                                "--report",
                                str(rep_p),
                            ]
                        )
                    self.assertEqual(code, 1)
                    self.assertEqual(out_p.read_bytes(), old_cat)
                    self.assertEqual([p.name for p in d.glob("*.tmp")], [])

        # Fail on validate --report fsync
        with tempfile.TemporaryDirectory() as tmp:
            d = Path(tmp)
            rep_p = d / "val_report.json"
            with mock.patch("pokoloom_catalog.builder.os.fsync", side_effect=OSError("fsync fail")):
                code = cli.main(
                    [
                        "validate",
                        "--input",
                        str(SAMPLE_CATALOG_PATH),
                        "--report",
                        str(rep_p),
                    ]
                )
            self.assertEqual(code, 1)
            self.assertFalse(rep_p.exists())
            self.assertEqual([p.name for p in d.glob("*.tmp")], [])

    def test_invalid_utf8_and_unicode_superscript_digits_exit_2_without_traceback(self) -> None:
        """Item 06: invalid UTF-8 bytes and Unicode superscript '²' must exit 2 cleanly without Traceback."""
        old_cat = b'{"keep":"intact"}\n'
        with tempfile.TemporaryDirectory() as tmp:
            t = Path(tmp)

            # Invalid UTF-8 in source.json
            src_utf8 = t / "src_utf8"
            shutil.copytree(SAMPLE_SOURCE_DIR, src_utf8)
            (src_utf8 / "source.json").write_bytes(b"\xff\xfe\x80\x81")
            out1 = t / "out1.json"
            out1.write_bytes(old_cat)
            err1 = io.StringIO()
            with contextlib.redirect_stderr(err1):
                c1 = cli.main(
                    [
                        "build",
                        "--adapter",
                        "local_csv",
                        "--input",
                        str(src_utf8),
                        "--output",
                        str(out1),
                    ]
                )
            self.assertEqual(c1, 2)
            self.assertEqual(out1.read_bytes(), old_cat)
            self.assertNotIn("Traceback", err1.getvalue())

            # Invalid UTF-8 in validate JSON
            bad_json = t / "bad_utf8.json"
            bad_json.write_bytes(b"\xff\xfe\x80\x81")
            err2 = io.StringIO()
            with contextlib.redirect_stderr(err2):
                c2 = cli.main(["validate", "--input", str(bad_json)])
            self.assertEqual(c2, 2)
            self.assertNotIn("Traceback", err2.getvalue())

            # Unicode superscript '²' in recipes.csv
            src_sup = t / "src_sup"
            shutil.copytree(SAMPLE_SOURCE_DIR, src_sup)
            rp = src_sup / "recipes.csv"
            rp.write_text(rp.read_text(encoding="utf-8").replace("mat_stone,2", "mat_stone,\u00b2", 1), encoding="utf-8")
            out3 = t / "out3.json"
            out3.write_bytes(old_cat)
            err3 = io.StringIO()
            with contextlib.redirect_stderr(err3):
                c3 = cli.main(
                    [
                        "build",
                        "--adapter",
                        "local_csv",
                        "--input",
                        str(src_sup),
                        "--output",
                        str(out3),
                    ]
                )
            self.assertEqual(c3, 2)
            self.assertEqual(out3.read_bytes(), old_cat)
            self.assertNotIn("Traceback", err3.getvalue())

            # Unicode superscript '²' in --demand
            err4 = io.StringIO()
            with contextlib.redirect_stderr(err4):
                c4 = cli.main(
                    [
                        "bom",
                        "--input",
                        str(SAMPLE_CATALOG_PATH),
                        "--demand",
                        "blk_brick=\u00b2",
                    ]
                )
            self.assertEqual(c4, 2)
            self.assertNotIn("Traceback", err4.getvalue())


if __name__ == "__main__":
    unittest.main()
