"""End-to-end determinism, strict CSV, schema alignment, compliance, and no-overwrite regression tests."""

from __future__ import annotations

import builtins
import contextlib
import copy
import errno
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import types
import unittest
from unittest import mock

TOOLS_CATALOG_DIR = Path(__file__).resolve().parents[1]
if str(TOOLS_CATALOG_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_CATALOG_DIR))

import cli  # noqa: E402

SAMPLE_SOURCE_DIR = TOOLS_CATALOG_DIR / "samples" / "sample_source"
SAMPLE_CATALOG_PATH = TOOLS_CATALOG_DIR / "samples" / "catalog.sample.json"


class TestCatalogPipeline(unittest.TestCase):
    @unittest.skipUnless(os.name == "posix", "POSIX file modes and umask")
    def test_atomic_outputs_keep_modes_or_follow_umask(self) -> None:
        from pokoloom_catalog.builder import atomic_write_outputs

        with tempfile.TemporaryDirectory() as tmp:
            for mask, old_mode in ((0o022, 0o640), (0o077, 0o644), (0o002, 0o600)):
                with self.subTest(mask=mask, old_mode=old_mode):
                    catalog = Path(tmp) / f"catalog-{mask}.json"
                    report = Path(tmp) / f"report-{mask}.json"
                    catalog.write_bytes(b"old")
                    catalog.chmod(old_mode)
                    previous = os.umask(mask)
                    try:
                        atomic_write_outputs(catalog, "new", report, "report")
                    finally:
                        os.umask(previous)
                    self.assertEqual(catalog.stat().st_mode & 0o777, old_mode)
                    self.assertEqual(report.stat().st_mode & 0o777, 0o666 & ~mask)

    def test_deep_json_and_recipe_chain_diagnostics(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "deep.json"

            def check(code, *args):
                result = subprocess.run(
                    [sys.executable, "-B", "-X", "utf8", str(TOOLS_CATALOG_DIR / "cli.py"),
                     *args, "--input", str(path)], capture_output=True, encoding="utf-8",
                )
                self.assertEqual(result.returncode, code, result.stderr[-150:])
                if code:
                    self.assertIn("depth", result.stderr)
                    self.assertNotIn("Traceback", result.stderr)
                    self.assertNotIn(path.parent.name, result.stderr)
                    self.assertEqual(result.stdout, "")

            path.write_text("[" * 3000 + "]" * 3000, "utf-8")
            with self.subTest(case="nested JSON"):
                check(2, "validate")

            cat = json.loads(SAMPLE_CATALOG_PATH.read_text("utf-8"))
            for i in range(1200):
                item = f"chain_{i:04}"
                recipe = f"craft:{item}:no_1"
                child = f"chain_{i+1:04}" if i < 1199 else "mat_stone"
                cat["items"].append(dict(
                    cat["items"][0], id=item, official_id=item, recipe_ids=[recipe], acquisition_status="craftable",
                ))
                cat["recipes"].append(dict(
                    cat["recipes"][0], id=recipe, method="craft", source_recipe_no="1", output_item_id=item,
                    ingredients=[{"kind": "item", "item_id": child, "quantity": 1, "wildcard_code": None}],
                ))
            path.write_text(json.dumps(cat), "utf-8")
            with self.subTest(case="acyclic chain"):
                check(0, "validate")
            with self.subTest(case="BOM depth"):
                check(2, "bom", "--demand", "chain_0000=1")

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

    @staticmethod
    def _invalid_structures(base):
        missing = copy.deepcopy(base)
        del missing["items"][0]["tags"]
        yield "missing_tags", missing

        extra = copy.deepcopy(base)
        extra["items"][0]["description"] = "unexpected"
        yield "extra_description", extra

        bounds = copy.deepcopy(base)
        bounds["placeables"][0]["rotation"]["bounds_by_deg"]["90"]["width"] = True
        yield "bool_bounds_width", bounds

        unhashable = copy.deepcopy(base)
        unhashable["items"][0]["recipe_ids"] = [{}]
        yield "unhashable_recipe_ids", unhashable

        for key, value in (("method", "print3d"), ("output_quantity", 0), ("ingredients", [])):
            recipe = copy.deepcopy(base)
            recipe["recipes"][0][key] = value
            yield key, recipe

    def test_validate_schema_alignment_counterexamples_exit_2(self) -> None:
        base = json.loads(SAMPLE_CATALOG_PATH.read_text(encoding="utf-8"))
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            for name, payload in self._invalid_structures(base):
                with self.subTest(case=name):
                    p = tmp_path / f"{name}.json"
                    p.write_text(json.dumps(payload, ensure_ascii=False), encoding="utf-8")
                    self.assertEqual(cli.main(["validate", "--input", str(p)]), 2)

    def test_draft_2020_12_agrees_on_shared_structures(self) -> None:
        try:
            from jsonschema import Draft202012Validator
        except ImportError as exc:
            if exc.name != "jsonschema":
                raise
            self.skipTest("optional jsonschema 4.x (Draft202012Validator) not installed")

        from pokoloom_catalog.models import CatalogFormatError
        from pokoloom_catalog.validator import validate_catalog

        path = TOOLS_CATALOG_DIR.parents[1] / "schemas" / "catalog.schema.json"
        schema = json.loads(path.read_text("utf-8"))
        Draft202012Validator.check_schema(schema)
        engine = Draft202012Validator(schema)
        base = json.loads(SAMPLE_CATALOG_PATH.read_text("utf-8"))
        engine.validate(base)
        validate_catalog(base)
        for name, payload in self._invalid_structures(base):
            with self.subTest(case=name):
                self.assertFalse(engine.is_valid(payload))
                with self.assertRaises(CatalogFormatError):
                    validate_catalog(payload)

    def test_draft_2020_12_skip_guard_handles_missing_and_legacy_jsonschema(self) -> None:
        legacy_mod = types.ModuleType("jsonschema")
        for label, entry in (("missing", None), ("legacy_3x", legacy_mod)):
            with self.subTest(case=label), mock.patch.dict(sys.modules, {"jsonschema": entry}):
                with self.assertRaisesRegex(unittest.SkipTest, r"jsonschema 4\.x"):
                    self.test_draft_2020_12_agrees_on_shared_structures()

        real_import = builtins.__import__
        for dep_exc in (
            ModuleNotFoundError("No module named 'referencing'", name="referencing"),
            ImportError("cannot import name 'x' from 'attrs'", name="attrs"),
        ):
            def fail_dep(name, *args, _exc=dep_exc, **kwargs):
                if name == "jsonschema":
                    raise _exc
                return real_import(name, *args, **kwargs)

            with self.subTest(dep_error=dep_exc.name), mock.patch.object(
                builtins, "__import__", side_effect=fail_dep
            ):
                with self.assertRaises(type(dep_exc)) as ctx:
                    self.test_draft_2020_12_agrees_on_shared_structures()
                self.assertEqual(ctx.exception.name, dep_exc.name)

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

    def test_pinned_xzonn_commit_and_license_consistency_without_locking_other_sources(self) -> None:
        """Round 3 Item 03: Xzonn pinned source must match commit 63e362cb (exit 2 otherwise)
        and license GPL-3.0-only (exit 3 otherwise), while non-Xzonn upstream_pinned sources remain allowed.
        """
        base = json.loads(SAMPLE_CATALOG_PATH.read_text(encoding="utf-8"))

        def make_xzonn_catalog(commit: str, lic: str) -> dict:
            d = copy.deepcopy(base)
            d["sources"][0].update(
                {
                    "source_id": "xzonn_pokopia_db",
                    "license": lic,
                    "kind": "upstream_pinned",
                    "upstream_repo": "Xzonn/PokemonPokopiaDatabase",
                    "upstream_commit": commit,
                }
            )
            for b in ("placeables", "items", "recipes"):
                for e in d[b]:
                    e["provenance"]["source_id"] = "xzonn_pokopia_db"
                    e["provenance"]["license"] = lic
            for p in d["placeables"]:
                p["verification"]["level"] = "upstream_static"
                p["placement_support"] = {
                    "auto_build_supported": False,
                    "install_type": "unknown",
                    "unsupported_reason": "install_type_and_rotation_unverified",
                }
            return d

        with tempfile.TemporaryDirectory() as tmp:
            t = Path(tmp)
            # Valid Xzonn pinned positive control
            p_ok = t / "xzonn_ok.json"
            p_ok.write_text(json.dumps(make_xzonn_catalog("63e362cb", "GPL-3.0-only"), ensure_ascii=False), encoding="utf-8")
            self.assertEqual(cli.main(["validate", "--input", str(p_ok)]), 0)
            self.assertEqual(cli.main(["bom", "--input", str(p_ok), "--demand", "blk_brick=1"]), 0)

            # Floating ref / mismatched commit -> exit 2 on validate and bom
            for bad_commit in ("main", "12345678"):
                with self.subTest(bad_commit=bad_commit):
                    p = t / f"bad_commit_{bad_commit}.json"
                    p.write_text(
                        json.dumps(make_xzonn_catalog(bad_commit, "GPL-3.0-only"), ensure_ascii=False),
                        encoding="utf-8",
                    )
                    self.assertEqual(cli.main(["validate", "--input", str(p)]), 2)
                    self.assertEqual(cli.main(["bom", "--input", str(p), "--demand", "blk_brick=1"]), 2)

            # Mismatched license (MIT on source + all entries) -> exit 3 on validate and bom
            p_mit = t / "bad_license_mit.json"
            p_mit.write_text(
                json.dumps(make_xzonn_catalog("63e362cb", "MIT"), ensure_ascii=False),
                encoding="utf-8",
            )
            self.assertEqual(cli.main(["validate", "--input", str(p_mit)]), 3)
            self.assertEqual(cli.main(["bom", "--input", str(p_mit), "--demand", "blk_brick=1"]), 3)

            # Non-Xzonn upstream_pinned source is NOT locked to Xzonn commit/license
            other = make_xzonn_catalog("abcdef12", "GPL-3.0-or-later")
            other["sources"][0]["source_id"] = "other_upstream"
            other["sources"][0]["upstream_repo"] = "example/other-db"
            for b in ("placeables", "items", "recipes"):
                for e in other[b]:
                    e["provenance"]["source_id"] = "other_upstream"
            p_other = t / "other_upstream.json"
            p_other.write_text(json.dumps(other, ensure_ascii=False), encoding="utf-8")
            self.assertEqual(cli.main(["validate", "--input", str(p_other)]), 0)

    def test_os_errors_never_leak_absolute_paths_or_tracebacks(self) -> None:
        """Round 3 Item 06a: real parent-is-file error and OSError with filename/filename2
        must exit 1, preserve old catalog, leave zero temp files, and emit no absolute paths or Traceback.
        """
        old_cat = b'{"keep":"safe"}\n'
        with tempfile.TemporaryDirectory() as tmp:
            t = Path(tmp)
            marker = t.name  # unique temp directory name that must not appear in stderr
            block_file = t / "block"
            block_file.write_text("not a dir", encoding="utf-8")
            out_p = t / "catalog.json"
            out_p.write_bytes(old_cat)

            # Real filesystem error: --report under regular file 'block' (build & validate)
            err_b = io.StringIO()
            with contextlib.redirect_stderr(err_b):
                cb = cli.main(
                    [
                        "build",
                        "--adapter",
                        "local_csv",
                        "--input",
                        str(SAMPLE_SOURCE_DIR),
                        "--output",
                        str(out_p),
                        "--report",
                        str(block_file / "report.json"),
                    ]
                )
            self.assertEqual(cb, 1)
            self.assertEqual(out_p.read_bytes(), old_cat)
            self.assertNotIn("Traceback", err_b.getvalue())
            self.assertNotIn(marker, err_b.getvalue())
            self.assertEqual([p.name for p in t.glob("*.tmp")], [])

            err_v = io.StringIO()
            with contextlib.redirect_stderr(err_v):
                cv = cli.main(
                    [
                        "validate",
                        "--input",
                        str(SAMPLE_CATALOG_PATH),
                        "--report",
                        str(block_file / "report.json"),
                    ]
                )
            self.assertEqual(cv, 1)
            self.assertNotIn("Traceback", err_v.getvalue())
            self.assertNotIn(marker, err_v.getvalue())
            self.assertEqual([p.name for p in t.glob("*.tmp")], [])

            # Mocked OSError carrying explicit filename and filename2 during os.replace in validate
            rep_p = t / "rep.json"
            os_err = OSError(errno.EACCES, "denied", str(t / "src.tmp"), None, str(rep_p))
            err_r = io.StringIO()
            with mock.patch("pokoloom_catalog.builder.os.replace", side_effect=os_err):
                with contextlib.redirect_stderr(err_r):
                    cr = cli.main(
                        [
                            "validate",
                            "--input",
                            str(SAMPLE_CATALOG_PATH),
                            "--report",
                            str(rep_p),
                        ]
                    )
            self.assertEqual(cr, 1)
            self.assertNotIn("Traceback", err_r.getvalue())
            self.assertNotIn(marker, err_r.getvalue())
            self.assertEqual([p.name for p in t.glob("*.tmp")], [])

    def test_overlong_integers_and_lone_surrogates_exit_2_without_traceback_or_paths(self) -> None:
        """Round 3 Item 06b: >4300-digit ints and lone surrogates exit 2 cleanly in real subprocesses;
        valid surrogate pairs pass.
        """
        cli_script = str(TOOLS_CATALOG_DIR / "cli.py")
        big_digits = "9" * (sys.get_int_max_str_digits() + 1)
        old_cat = b'{"keep":"intact"}\n'

        def run_cli(*args: str) -> subprocess.CompletedProcess[str]:
            return subprocess.run(
                [sys.executable, "-B", "-X", "utf8", cli_script, *args],
                capture_output=True,
                text=True,
                encoding="utf-8",
            )

        with tempfile.TemporaryDirectory() as tmp:
            t = Path(tmp)
            marker = t.name

            # 1) 4301 digits in recipes.csv quantity
            s1 = t / "s1"
            shutil.copytree(SAMPLE_SOURCE_DIR, s1)
            rp = s1 / "recipes.csv"
            rp.write_text(rp.read_text("utf-8").replace("mat_stone,2", f"mat_stone,{big_digits}", 1), "utf-8")
            o1 = t / "o1.json"
            o1.write_bytes(old_cat)
            r1 = run_cli("build", "--adapter", "local_csv", "--input", str(s1), "--output", str(o1))
            self.assertEqual(r1.returncode, 2)
            self.assertEqual(o1.read_bytes(), old_cat)
            self.assertNotIn("Traceback", r1.stderr)
            self.assertNotIn(marker, r1.stderr)

            # 2) 4301 digits in placeables.csv dimensions axis
            s2 = t / "s2"
            shutil.copytree(SAMPLE_SOURCE_DIR, s2)
            pp = s2 / "placeables.csv"
            pp.write_text(pp.read_text("utf-8").replace("1×1×1", f"{big_digits}×1×1", 1), "utf-8")
            o2 = t / "o2.json"
            o2.write_bytes(old_cat)
            r2 = run_cli("build", "--adapter", "local_csv", "--input", str(s2), "--output", str(o2))
            self.assertEqual(r2.returncode, 2)
            self.assertEqual(o2.read_bytes(), old_cat)
            self.assertNotIn("Traceback", r2.stderr)
            self.assertNotIn(marker, r2.stderr)

            # 3) 4301 digits as JSON integer in validate
            p3 = t / "big_int.json"
            p3.write_text(
                SAMPLE_CATALOG_PATH.read_text("utf-8").replace('"output_quantity": 10', f'"output_quantity": {big_digits}', 1),
                "utf-8",
            )
            r3 = run_cli("validate", "--input", str(p3))
            self.assertEqual(r3.returncode, 2)
            self.assertNotIn("Traceback", r3.stderr)
            self.assertNotIn(marker, r3.stderr)

            # 4) 4301 digits in --demand
            r4 = run_cli("bom", "--input", str(SAMPLE_CATALOG_PATH), "--demand", f"blk_brick={big_digits}")
            self.assertEqual(r4.returncode, 2)
            self.assertNotIn("Traceback", r4.stderr)
            self.assertNotIn(marker, r4.stderr)

            # 5) Lone high surrogate \ud800 in source.json notes -> exit 2, old catalog untouched
            s5 = t / "s5"
            shutil.copytree(SAMPLE_SOURCE_DIR, s5)
            sp5 = s5 / "source.json"
            sp5.write_text(
                sp5.read_text("utf-8").replace('"PokoLoom Contributors"', '"\\ud800"', 1),
                "utf-8",
            )
            o5 = t / "o5.json"
            o5.write_bytes(old_cat)
            r5 = run_cli("build", "--adapter", "local_csv", "--input", str(s5), "--output", str(o5))
            self.assertEqual(r5.returncode, 2)
            self.assertEqual(o5.read_bytes(), old_cat)
            self.assertNotIn("Traceback", r5.stderr)
            self.assertNotIn(marker, r5.stderr)

            # 6) Valid surrogate pair \ud83d\ude00 -> passes build & validate
            s6 = t / "s6"
            shutil.copytree(SAMPLE_SOURCE_DIR, s6)
            sp6 = s6 / "source.json"
            sp6.write_text(
                sp6.read_text("utf-8").replace('"PokoLoom Contributors"', '"PokoLoom \\ud83d\\ude00"', 1),
                "utf-8",
            )
            o6 = t / "o6.json"
            r6 = run_cli("build", "--adapter", "local_csv", "--input", str(s6), "--output", str(o6))
            self.assertEqual(r6.returncode, 0, msg=r6.stderr)
            self.assertEqual(run_cli("validate", "--input", str(o6)).returncode, 0)

    def test_computed_int_digit_overflow_exits_2_and_representable_n_digit_controls_pass(self) -> None:
        """Round 4 Item 06b: N-digit inputs whose computed outputs/products exceed N digits
        must exit 2 cleanly in subprocesses (no Traceback, no absolute path, no partial stdout JSON,
        old catalog/report preserved, no temp leftovers), while representable N-digit / (N-1)-digit
        demands still pass.
        """
        cli_script = str(TOOLS_CATALOG_DIR / "cli.py")
        n_limit = sys.get_int_max_str_digits()
        d_full = "9" * n_limit
        d_minus_1 = "9" * (n_limit - 1)
        old_cat = b'{"existing":"catalog"}\n'
        old_rep = b'{"existing":"report"}\n'
        cwd_marker = str(Path.cwd())

        def run_cli(*args: str) -> subprocess.CompletedProcess[str]:
            return subprocess.run(
                [sys.executable, "-B", "-X", "utf8", cli_script, *args],
                capture_output=True,
                text=True,
                encoding="utf-8",
            )

        # Positive controls: 4299-digit furn_table_2x1x2 and 4300-digit blk_brick succeed
        r_pos_table = run_cli("bom", "--input", str(SAMPLE_CATALOG_PATH), "--demand", f"furn_table_2x1x2={d_minus_1}")
        self.assertEqual(r_pos_table.returncode, 0, msg=r_pos_table.stderr)
        pos_table_data = json.loads(r_pos_table.stdout)
        self.assertIn("mat_wood", pos_table_data["base_materials"])

        r_pos_brick = run_cli("bom", "--input", str(SAMPLE_CATALOG_PATH), "--demand", f"blk_brick={d_full}")
        self.assertEqual(r_pos_brick.returncode, 0, msg=r_pos_brick.stderr)
        pos_brick_data = json.loads(r_pos_brick.stdout)
        self.assertEqual(pos_brick_data["surplus"]["blk_brick"], 1)

        # Overflow trigger 1a: BOM multiplication overflow (furn_table_2x1x2 = 9*N -> wood has N+1 digits)
        r_ov_mul = run_cli("bom", "--input", str(SAMPLE_CATALOG_PATH), "--demand", f"furn_table_2x1x2={d_full}")
        self.assertEqual(r_ov_mul.returncode, 2)
        self.assertEqual(r_ov_mul.stdout, "")
        self.assertNotIn("Traceback", r_ov_mul.stderr)
        self.assertNotIn(cwd_marker, r_ov_mul.stderr)

        # Overflow trigger 1b: BOM duplicate --demand sum overflow (mat_stone = 9*N twice)
        r_ov_sum = run_cli(
            "bom",
            "--input",
            str(SAMPLE_CATALOG_PATH),
            "--demand",
            f"mat_stone={d_full}",
            "--demand",
            f"mat_stone={d_full}",
        )
        self.assertEqual(r_ov_sum.returncode, 2)
        self.assertEqual(r_ov_sum.stdout, "")
        self.assertNotIn("Traceback", r_ov_sum.stderr)
        self.assertNotIn(cwd_marker, r_ov_sum.stderr)

        # Overflow trigger 2: footprint mismatch where width * depth exceeds N digits (build, validate, bom)
        with tempfile.TemporaryDirectory() as tmp:
            t = Path(tmp)
            marker = t.name

            # 2a) build via placeables.csv with D×1×2 and footprint 1
            src = t / "src"
            shutil.copytree(SAMPLE_SOURCE_DIR, src)
            pp = src / "placeables.csv"
            pp.write_text(pp.read_text("utf-8").replace("1×1×1", f"{d_full}×1×2", 1), "utf-8")
            out_p = t / "catalog.json"
            rep_p = t / "report.json"
            out_p.write_bytes(old_cat)
            rep_p.write_bytes(old_rep)

            r_build = run_cli(
                "build",
                "--adapter",
                "local_csv",
                "--input",
                str(src),
                "--output",
                str(out_p),
                "--report",
                str(rep_p),
            )
            self.assertEqual(r_build.returncode, 2)
            self.assertEqual(r_build.stdout, "")
            self.assertEqual(out_p.read_bytes(), old_cat)
            self.assertEqual(rep_p.read_bytes(), old_rep)
            self.assertNotIn("Traceback", r_build.stderr)
            self.assertNotIn(marker, r_build.stderr)
            self.assertNotIn(cwd_marker, r_build.stderr)
            self.assertEqual([p.name for p in t.glob("*.tmp")], [])

            # 2b) validate & bom via JSON copy with width=int(D), depth=2, footprint_cells=1
            bad_json = t / "fp_overflow.json"
            bad_json.write_text(
                SAMPLE_CATALOG_PATH.read_text("utf-8").replace(
                    '"depth": 1,\n        "height": 1,\n        "width": 1',
                    f'"depth": 2,\n        "height": 1,\n        "width": {d_full}',
                    1,
                ),
                "utf-8",
            )
            for sub_args in (
                ("validate", "--input", str(bad_json)),
                ("bom", "--input", str(bad_json), "--demand", "blk_brick=1"),
            ):
                r_sub = run_cli(*sub_args)
                self.assertEqual(r_sub.returncode, 2)
                self.assertEqual(r_sub.stdout, "")
                self.assertNotIn("Traceback", r_sub.stderr)
                self.assertNotIn(marker, r_sub.stderr)
                self.assertNotIn(cwd_marker, r_sub.stderr)


if __name__ == "__main__":
    unittest.main()
