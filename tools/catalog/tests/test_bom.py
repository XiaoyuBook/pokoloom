"""Multi-recipe BOM expansion, pure-integer batching, wildcard, and cycle tests."""

from __future__ import annotations

import contextlib
import copy
import io
from itertools import permutations
import json
from pathlib import Path
import sys
import unittest

TOOLS_CATALOG_DIR = Path(__file__).resolve().parents[1]
if str(TOOLS_CATALOG_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_CATALOG_DIR))

import cli  # noqa: E402
from pokoloom_catalog.models import CatalogFormatError, ceil_div_batches, expand_bom  # noqa: E402

SAMPLE_CATALOG_PATH = TOOLS_CATALOG_DIR / "samples" / "catalog.sample.json"


class TestBomExpansion(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.sample_catalog = json.loads(SAMPLE_CATALOG_PATH.read_text(encoding="utf-8"))

    def test_portable_bom_cases(self) -> None:
        path = SAMPLE_CATALOG_PATH.with_name("bom.cases.json")
        vectors = json.loads(path.read_text("utf-8"))
        self.assertEqual(path.parent / vectors["catalog"], SAMPLE_CATALOG_PATH)
        self.assertTrue(vectors["cases"])
        for case in vectors["cases"]:
            with self.subTest(case=case["name"]):
                args = ["bom", "--input", str(SAMPLE_CATALOG_PATH)]
                for item, qty in case["demands"].items():
                    args.extend(["--demand", f"{item}={qty}"])
                if "method_priority" in case:
                    args.extend(["--method-priority", ", ".join(case["method_priority"])])
                for item, recipe in case.get("recipe_overrides", {}).items():
                    args.extend(["--override", f"{item}={recipe}"])
                out = io.StringIO()
                with contextlib.redirect_stdout(out):
                    self.assertEqual(cli.main(args), 0)
                self.assertEqual(json.loads(out.getvalue()), case["expected"])

    def test_pure_integer_ceil_div_large_counterexample(self) -> None:
        """Pinned counterexample where float math (math.ceil(a / b)) loses precision."""
        required = 11258999068426241  # 2**53 + 1
        output_qty = 10
        batches, surplus = ceil_div_batches(required, output_qty)
        self.assertEqual(batches, 1125899906842625)
        self.assertEqual(surplus, 9)
        self.assertTrue(0 <= surplus < output_qty)
        self.assertEqual(batches * output_qty - required, surplus)

    def test_ceil_div_property_grid(self) -> None:
        for req in (1, 2, 9, 10, 11, 100, 101, 2**53 + 1, 2**60 + 7):
            for out_qty in (1, 2, 3, 5, 10, 17):
                batches, surplus = ceil_div_batches(req, out_qty)
                self.assertEqual(batches * out_qty - req, surplus)
                self.assertGreaterEqual(surplus, 0)
                self.assertLess(surplus, out_qty)
                self.assertGreaterEqual(batches * out_qty, req)
                self.assertLess((batches - 1) * out_qty, req)

    def test_multi_recipe_priority_and_override(self) -> None:
        # Default priority prefers craft (batch 10 -> 2 batches for 11 bricks, surplus 9)
        bom_craft = expand_bom(self.sample_catalog, {"blk_brick": 11})
        self.assertEqual(bom_craft["selected_recipes"]["blk_brick"], "craft:blk_brick:no_101")
        self.assertEqual(bom_craft["base_materials"], {"mat_stone": 4})
        self.assertEqual(bom_craft["surplus"], {"blk_brick": 9})

        # Switching priority to print_3d selects 1-per-batch resin recipe
        bom_print = expand_bom(
            self.sample_catalog,
            {"blk_brick": 11},
            method_priority=("print_3d", "craft", "cook"),
        )
        self.assertEqual(bom_print["selected_recipes"]["blk_brick"], "print_3d:blk_brick:idx_1")
        self.assertEqual(bom_print["base_materials"], {"mat_resin": 11})
        self.assertEqual(bom_print["surplus"], {})

        # Explicit recipe override
        bom_override = expand_bom(
            self.sample_catalog,
            {"blk_brick": 3},
            recipe_overrides={"blk_brick": "print_3d:blk_brick:idx_1"},
        )
        self.assertEqual(bom_override["base_materials"], {"mat_resin": 3})

    def test_bad_bom_options_never_print_a_fallback(self) -> None:
        cases = [
            ("blk_brick=1", ["--method-priority", value], "method-priority")
            for value in ("print3d,craft", "", " ", ",craft", "craft,", "cook, ,craft", "craft, craft")
        ]
        cases.extend([
            ("blk_brick=1", ["--method-priority", "print3d", "--method-priority", "craft"], "method-priority"),
            ("blk_brick=1", ["--override", "nosuch=x"], "nosuch"),
            ("blk_brick=1", ["--override", "dish_stew=missing"], "missing"),
            ("blk_brick=1", ["--override", "mat_stone=cook:dish_stew:no_203"], "mat_stone"),
            ("dish_stew=2", ["--override", "dish_stew=cook:dish_stew:no_202"], "cook:dish_stew:no_202"),
            ("blk_brick=1", ["--override", "blk_brick=craft:blk_brick:no_101",
                             "--override", " blk_brick = print_3d:blk_brick:idx_1"], "Duplicate"),
        ])
        for demand, options, reason in cases:
            with self.subTest(options=options):
                out, err = io.StringIO(), io.StringIO()
                with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                    code = cli.main(["bom", "--input", str(SAMPLE_CATALOG_PATH),
                                     "--demand", demand, *options])
                self.assertEqual(code, 2)
                self.assertEqual(out.getvalue(), "")
                self.assertIn(reason, err.getvalue())

    def test_repeatable_demands_and_distinct_overrides(self) -> None:
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            code = cli.main([
                "bom", "--input", str(SAMPLE_CATALOG_PATH),
                "--demand", "blk_brick=1", "--demand", "blk_brick=2", "--demand", "dish_stew=1",
                "--override", "blk_brick=print_3d:blk_brick:idx_1", "--override", "dish_stew=cook:dish_stew:no_203",
            ])
        self.assertEqual(code, 0)
        self.assertEqual(json.loads(out.getvalue())["base_materials"],
                         {"mat_resin": 3, "mat_flour": 1, "mat_herb": 1})

    def test_priority_subsets_and_unreached_overrides(self) -> None:
        demand = {"blk_brick": 1}
        for priority in ((), ("craft", ""), ("cook", "cook"), ("print3d",)):
            with self.subTest(priority=priority), self.assertRaises(CatalogFormatError):
                expand_bom(self.sample_catalog, demand, method_priority=priority)
        for item, recipe in (("nosuch", "x"), ("dish_stew", "x"), ("mat_stone", "cook:dish_stew:no_203")):
            with self.subTest(item=item), self.assertRaises(CatalogFormatError):
                expand_bom(self.sample_catalog, demand, recipe_overrides={item: recipe})
        for size in (1, 2, 3):
            for priority in permutations(("craft", "print_3d", "cook"), size):
                with self.subTest(priority=priority):
                    bom = expand_bom(self.sample_catalog, demand, method_priority=priority,
                                     recipe_overrides={"dish_stew": "cook:dish_stew:no_203"})
                    first = next((m for m in priority if m != "cook"), "craft")
                    expected = {"mat_stone": 2} if first == "craft" else {"mat_resin": 1}
                    self.assertEqual(bom["base_materials"], expected)

    def test_topological_shared_batch_aggregation(self) -> None:
        # furn_table_2x1x2 needs 3 mat_plank + 2 mat_wood; furn_bench_2x1x1 needs 2 mat_plank.
        # Combined mat_plank demand = 5 -> ceil(5 / 2) = 3 batches (surplus 1), costing 9 mat_wood.
        # Total mat_wood = 9 + 2 = 11.
        bom = expand_bom(
            self.sample_catalog,
            {"furn_table_2x1x2": 1, "furn_bench_2x1x1": 1},
        )
        self.assertEqual(bom["base_materials"], {"mat_wood": 11})
        self.assertEqual(bom["surplus"], {"mat_plank": 1})

    def test_self_cycle_fallback_and_pure_cycle(self) -> None:
        # dish_stew has self-cycle recipe no_202 and acyclic alternative no_203
        bom_fallback = expand_bom(self.sample_catalog, {"dish_stew": 2})
        self.assertEqual(bom_fallback["selected_recipes"]["dish_stew"], "cook:dish_stew:no_203")
        self.assertEqual(bom_fallback["base_materials"], {"mat_flour": 2, "mat_herb": 2})
        self.assertEqual(bom_fallback["cyclic_items"], [])

        # dish_pure_cycle has only a self-cycle -> recorded in cyclic_items
        bom_cyclic = expand_bom(self.sample_catalog, {"dish_pure_cycle": 1})
        self.assertEqual(bom_cyclic["cyclic_items"], ["dish_pure_cycle"])
        self.assertEqual(bom_cyclic["base_materials"], {})

    def test_indirect_cycle_fallback(self) -> None:
        """Indirect 2-node cycle A -> B -> A must backtrack and select alternative A -> mat_stone."""
        cat = copy.deepcopy(self.sample_catalog)
        prov = cat["items"][0]["provenance"]
        cat["items"].extend(
            [
                {
                    "id": "cyc_a",
                    "official_id": "CYC_A",
                    "names": {"zh": "环A", "ja": None, "en": None},
                    "disambiguation": None,
                    "category": None,
                    "tags": [],
                    "asset_key": "pokopia:sample/cyc_a",
                    "searchable": True,
                    "recipe_ids": ["craft:cyc_a:no_1", "craft:cyc_a:no_2"],
                    "acquisition_status": "craftable",
                    "provenance": prov,
                    "unknown_fields": {},
                },
                {
                    "id": "cyc_b",
                    "official_id": "CYC_B",
                    "names": {"zh": "环B", "ja": None, "en": None},
                    "disambiguation": None,
                    "category": None,
                    "tags": [],
                    "asset_key": "pokopia:sample/cyc_b",
                    "searchable": True,
                    "recipe_ids": ["craft:cyc_b:no_1"],
                    "acquisition_status": "craftable",
                    "provenance": prov,
                    "unknown_fields": {},
                },
            ]
        )
        cat["recipes"].extend(
            [
                {
                    "id": "craft:cyc_a:no_1",
                    "method": "craft",
                    "source_recipe_no": "1",
                    "output_item_id": "cyc_a",
                    "output_quantity": 1,
                    "ingredients": [{"kind": "item", "item_id": "cyc_b", "wildcard_code": None, "quantity": 1}],
                    "provenance": prov,
                    "unknown_fields": {},
                },
                {
                    "id": "craft:cyc_a:no_2",
                    "method": "craft",
                    "source_recipe_no": "2",
                    "output_item_id": "cyc_a",
                    "output_quantity": 1,
                    "ingredients": [{"kind": "item", "item_id": "mat_stone", "wildcard_code": None, "quantity": 2}],
                    "provenance": prov,
                    "unknown_fields": {},
                },
                {
                    "id": "craft:cyc_b:no_1",
                    "method": "craft",
                    "source_recipe_no": "1",
                    "output_item_id": "cyc_b",
                    "output_quantity": 1,
                    "ingredients": [{"kind": "item", "item_id": "cyc_a", "wildcard_code": None, "quantity": 1}],
                    "provenance": prov,
                    "unknown_fields": {},
                },
            ]
        )
        bom = expand_bom(cat, {"cyc_a": 3})
        self.assertEqual(bom["selected_recipes"]["cyc_a"], "craft:cyc_a:no_2")
        self.assertEqual(bom["base_materials"], {"mat_stone": 6})
        self.assertEqual(bom["cyclic_items"], [])
        for target in ("cyc_a", "cyc_b"):
            with self.subTest(target=target), self.assertRaisesRegex(CatalogFormatError, "craft:cyc_a:no_1"):
                expand_bom(cat, {target: 1}, recipe_overrides={"cyc_a": "craft:cyc_a:no_1"})

        # A can backtrack to stone without breaking B's explicit choice.
        bom = expand_bom(cat, {"cyc_a": 1, "cyc_b": 1}, recipe_overrides={"cyc_b": "craft:cyc_b:no_1"})
        self.assertEqual(bom["base_materials"], {"mat_stone": 4})

    def test_wildcard_ingredient_aggregation(self) -> None:
        bom = expand_bom(self.sample_catalog, {"dish_soup": 3})
        self.assertEqual(bom["base_materials"], {"mat_flour": 3})
        self.assertEqual(bom["wildcard_materials"], {"0": 6})

    def test_external_or_unmapped_distinguished_from_base_materials(self) -> None:
        # Direct demand on external_or_unmapped placeable (wall_lamp_01)
        bom_direct = expand_bom(self.sample_catalog, {"wall_lamp_01": 2})
        self.assertEqual(bom_direct["external_or_unmapped"], {"wall_lamp_01": 2})
        self.assertEqual(bom_direct["base_materials"], {})
        self.assertEqual(bom_direct["unresolved_items"], [])

        # Intermediate ingredient that is external_or_unmapped (item_unmapped_relic) + base mat_stone
        cat = copy.deepcopy(self.sample_catalog)
        prov = cat["items"][0]["provenance"]
        cat["items"].append(
            {
                "id": "craft_relic_box",
                "official_id": "S9901",
                "names": {"zh": "陶片礼盒", "ja": None, "en": None},
                "disambiguation": None,
                "category": "杂项",
                "tags": [],
                "asset_key": "pokopia:sample/craft_relic_box",
                "searchable": True,
                "recipe_ids": ["craft:craft_relic_box:no_901"],
                "acquisition_status": "craftable",
                "provenance": prov,
                "unknown_fields": {},
            }
        )
        cat["recipes"].append(
            {
                "id": "craft:craft_relic_box:no_901",
                "method": "craft",
                "source_recipe_no": "901",
                "output_item_id": "craft_relic_box",
                "output_quantity": 2,
                "ingredients": [
                    {"kind": "item", "item_id": "item_unmapped_relic", "wildcard_code": None, "quantity": 3},
                    {"kind": "item", "item_id": "mat_stone", "wildcard_code": None, "quantity": 1},
                ],
                "provenance": prov,
                "unknown_fields": {},
            }
        )
        bom_inter = expand_bom(cat, {"craft_relic_box": 3})
        # 3 needed, output_quantity=2 -> 2 batches (surplus 1) -> 6 relic, 2 stone
        self.assertEqual(bom_inter["base_materials"], {"mat_stone": 2})
        self.assertEqual(bom_inter["external_or_unmapped"], {"item_unmapped_relic": 6})
        self.assertEqual(bom_inter["surplus"], {"craft_relic_box": 1})


if __name__ == "__main__":
    unittest.main()
