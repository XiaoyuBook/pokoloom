"""Source adapters for LocalCsvSourceAdapter and XzonnTsvSourceAdapter."""

from __future__ import annotations

from collections import defaultdict
import csv
import hashlib
import io
import json
from pathlib import Path
from typing import Any, Protocol

from .models import (
    ALLOWED_INSTALL_TYPES,
    ALLOWED_RECIPE_METHODS,
    ALLOWED_ROTATION_MODES,
    ALLOWED_SOURCE_KINDS,
    ALLOWED_TERRAIN_CLASSES,
    ALLOWED_VERIFICATION_LEVELS,
    COORDINATE_SYSTEM,
    GEOMETRY_AUTHORITY,
    PINNED_XZONN_COMMIT,
    PINNED_XZONN_LICENSE,
    PINNED_XZONN_REPO,
    RESERVED_UPSTREAM_SOURCE_IDS,
    SCHEMA_VERSION,
    CatalogComplianceError,
    CatalogError,
    CatalogFormatError,
    CatalogIOError,
    compute_rotation,
    format_safe_os_error,
    parse_ascii_positive_int,
    parse_dimensions,
    validate_source_identity,
)

# Trusted tool-side baselines for Xzonn/PokemonPokopiaDatabase@63e362cb
PINNED_XZONN_BASELINES: dict[str, dict[str, Any]] = {
    "item.txt": {
        "sha256": "f3761450a0dae6d5780b390f462685586e89551856925cca4e12c1908eda5fe6",
        "record_count": 3919,
    },
    "item-placement.txt": {
        "sha256": "cb9fc11c648bd0e644927875a48eee668ffb904f267aec803afac477472a86d2",
        "record_count": 1760,
    },
    "item-recipe.txt": {
        "sha256": "e187b99ed4e53a82a9eb72a68f121dc7a0f230049233f2373ce0bbf87ca0a4a3",
        "record_count": 2569,
    },
    "item-search.txt": {
        "sha256": "fd8f917a97d8428ad0f6d636da3ec7c7a2d5a1d7033abe1d34ada73776bce3f8",
        "record_count": 1,
        "distinct_ids": 207,
    },
}

# Static column classification for Xzonn TSV files (never dynamically widened)
XZONN_ITEM_EXTRACTED_COLUMNS = ("编号", "中文名", "日文名", "英文名", "分类", "标签")
XZONN_ITEM_EXCLUDED_COLUMNS = ("图标", "图鉴说明", "获得方式", "交易价值", "喜欢的类别")
XZONN_ITEM_EXPECTED_COLUMNS = frozenset(XZONN_ITEM_EXTRACTED_COLUMNS) | frozenset(
    XZONN_ITEM_EXCLUDED_COLUMNS
)
XZONN_PLACEMENT_EXPECTED_COLUMNS = frozenset(("道具", "尺寸", "占地", "上色", "彩绘", "拼接"))
XZONN_RECIPE_EXPECTED_COLUMNS = frozenset(("道具编号", "方式", "配方编号", "产出数量", "材料"))
XZONN_SEARCH_EXPECTED_COLUMNS = frozenset(("不可搜索的方块",))

XZONN_METHOD_MAP = {
    "0": "craft",
    "1": "cook",
    "2": "print_3d",
}

# Static column allowlists for LocalCsvSourceAdapter (never dynamically widened)
LOCAL_ITEMS_COLUMNS = frozenset(
    (
        "id",
        "official_id",
        "name_zh",
        "name_ja",
        "name_en",
        "disambiguation",
        "category",
        "tags",
        "asset_key",
        "searchable",
        "is_base_material",
    )
)
LOCAL_PLACEABLES_COLUMNS = frozenset(
    (
        "id",
        "official_id",
        "name_zh",
        "name_ja",
        "name_en",
        "disambiguation",
        "category",
        "tags",
        "asset_key",
        "dimensions",
        "footprint_cells",
        "rotation_mode",
        "paint_parts",
        "pattern_parts",
        "linking_adjustable",
        "install_type",
        "auto_build_supported",
        "unsupported_reason",
        "searchable",
        "collision_solid",
        "terrain_class",
        "building_dimensions",
        "verification_level",
        "verification_notes",
    )
)
LOCAL_RECIPES_COLUMNS = frozenset(
    ("output_item_id", "method", "source_recipe_no", "output_quantity", "ingredients")
)


def load_json_strict(path: Path) -> Any:
    """Load JSON while rejecting duplicate object keys, invalid UTF-8, overlong ints, and non-finite constants."""
    if not path.is_file():
        raise CatalogIOError(f"Missing required JSON file: {path.name}")
    try:
        raw = path.read_text(encoding="utf-8-sig")
    except UnicodeDecodeError as exc:
        raise CatalogFormatError(f"Invalid UTF-8 encoding in {path.name}", code="invalid_json") from exc
    except OSError as exc:
        raise CatalogIOError(
            f"Failed to read JSON file {path.name}: {format_safe_os_error(exc)}"
        ) from exc

    def _reject_duplicates(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
        result: dict[str, Any] = {}
        for key, value in pairs:
            if key in result:
                raise CatalogFormatError(f"Duplicate JSON key {key!r} in {path.name}", code="duplicate_json_key")
            result[key] = value
        return result

    def _reject_non_finite(token: str) -> Any:
        raise CatalogFormatError(f"Non-finite JSON constant {token!r} is forbidden in {path.name}", code="invalid_json")

    try:
        return json.loads(
            raw,
            object_pairs_hook=_reject_duplicates,
            parse_constant=_reject_non_finite,
        )
    except CatalogError:
        raise
    except RecursionError as exc:
        raise CatalogFormatError(f"JSON nesting exceeds depth limit in {path.name}", code="json_depth") from exc
    except (json.JSONDecodeError, ValueError) as exc:
        raise CatalogFormatError(f"Invalid JSON or unrepresentable value in {path.name}", code="invalid_json") from exc


def _normalize_utf8_lf(path: Path) -> tuple[str, str]:
    if not path.is_file():
        raise CatalogIOError(f"Missing required input file: {path.name}")
    try:
        raw = path.read_bytes()
    except OSError as exc:
        raise CatalogIOError(
            f"Failed to read input file {path.name}: {format_safe_os_error(exc)}"
        ) from exc
    try:
        text = raw.decode("utf-8-sig").replace("\r\n", "\n").replace("\r", "\n")
    except UnicodeDecodeError as exc:
        raise CatalogFormatError(f"Invalid UTF-8 encoding in {path.name}") from exc
    sha256 = hashlib.sha256(text.encode("utf-8")).hexdigest()
    return text, sha256


def _parse_strict_tsv(
    text: str,
    filename: str,
    expected_columns: frozenset[str],
) -> list[tuple[int, dict[str, str]]]:
    lines = [(n, line) for n, line in enumerate(text.split("\n"), 1) if line != ""]
    if not lines:
        raise CatalogFormatError(f"Empty TSV file: {filename}")
    header = lines[0][1].split("\t")
    if len(header) != len(set(header)):
        raise CatalogFormatError(f"Duplicate header columns in {filename}: {header!r}")
    header_set = set(header)
    missing = sorted(expected_columns - header_set)
    unexpected = sorted(header_set - expected_columns)
    if missing:
        raise CatalogFormatError(f"Missing required columns in {filename}: {missing}")
    if unexpected:
        raise CatalogFormatError(f"Unexpected columns in {filename}: {unexpected}")

    rows: list[tuple[int, dict[str, str]]] = []
    expected_len = len(header)
    for line_no, line in lines[1:]:
        cells = line.split("\t")
        if len(cells) != expected_len:
            raise CatalogFormatError(
                f"Column count mismatch in {filename} line {line_no}: "
                f"expected {expected_len}, got {len(cells)}"
            )
        rows.append((line_no, dict(zip(header, cells))))
    return rows


def _check_csv_balanced_quotes(text: str, filename: str) -> None:
    """Reject unclosed quoted fields that Python's csv.reader tolerates at EOF."""
    in_quotes = False
    i = 0
    n = len(text)
    at_field_start = True
    while i < n:
        ch = text[i]
        if in_quotes:
            if ch == '"':
                if i + 1 < n and text[i + 1] == '"':
                    i += 2
                    continue
                in_quotes = False
                at_field_start = False
            i += 1
        else:
            if ch == '"' and at_field_start:
                in_quotes = True
                at_field_start = False
            elif ch == '"':
                raise CatalogFormatError(f"Malformed quote inside unquoted field in {filename}")
            elif ch in (",", "\n"):
                at_field_start = True
            else:
                at_field_start = False
            i += 1
    if in_quotes:
        raise CatalogFormatError(f"Unclosed quoted field in {filename}")


def _parse_strict_csv(
    path: Path,
    expected_columns: frozenset[str],
) -> list[dict[str, str]]:
    text, _ = _normalize_utf8_lf(path)
    _check_csv_balanced_quotes(text, path.name)
    reader = csv.reader(io.StringIO(text, newline=""), strict=True)
    try:
        header = next(reader)
    except StopIteration as exc:
        raise CatalogFormatError(f"Empty CSV file: {path.name}") from exc
    except csv.Error as exc:
        raise CatalogFormatError(f"Malformed CSV syntax in {path.name}: {exc}") from exc

    if any("\n" in h or "\r" in h for h in header):
        raise CatalogFormatError(f"Embedded newline in CSV header of {path.name}")
    if len(header) != len(set(header)):
        raise CatalogFormatError(f"Duplicate header columns in {path.name}: {header!r}")
    header_set = set(header)
    missing = sorted(expected_columns - header_set)
    unexpected = sorted(header_set - expected_columns)
    if missing:
        raise CatalogFormatError(f"Missing required columns in {path.name}: {missing}")
    if unexpected:
        raise CatalogFormatError(f"Unexpected columns in {path.name}: {unexpected}")

    rows: list[dict[str, str]] = []
    expected_len = len(header)
    try:
        for row_num, cells in enumerate(reader, start=2):
            # Skip only true physical empty lines ([]); comma-separated empty fields must be validated
            if not cells:
                continue
            if len(cells) != expected_len:
                raise CatalogFormatError(
                    f"Column count mismatch in {path.name} row {row_num}: "
                    f"expected {expected_len}, got {len(cells)}"
                )
            for col_name, cell in zip(header, cells):
                if "\n" in cell or "\r" in cell:
                    raise CatalogFormatError(
                        f"Illegal embedded newline in {path.name} row {row_num} column {col_name!r}"
                    )
            rows.append(dict(zip(header, cells)))
    except csv.Error as exc:
        raise CatalogFormatError(f"Malformed CSV syntax in {path.name}: {exc}") from exc
    return rows


def _parse_int_parts(raw: str, field_name: str, context: str) -> list[int]:
    value = raw.strip()
    if not value:
        return []
    parts: list[int] = []
    for token in value.split("|"):
        parts.append(parse_ascii_positive_int(token, field_name, context))
    if len(parts) != len(set(parts)):
        raise CatalogFormatError(f"Duplicate {field_name} entries {raw!r} in {context}")
    return sorted(parts)


def _parse_bool_strict(raw: str, field_name: str, context: str) -> bool:
    val = raw.strip().lower()
    if val in ("true", "1"):
        return True
    if val in ("false", "0"):
        return False
    raise CatalogFormatError(f"Invalid boolean {field_name}={raw!r} in {context}")


def _parse_optional_bool(raw: str, field_name: str, context: str) -> bool | None:
    if raw.strip() == "":
        return None
    return _parse_bool_strict(raw, field_name, context)


def _parse_positive_int(raw: str, field_name: str, context: str) -> int:
    return parse_ascii_positive_int(raw, field_name, context)


def _parse_ingredients_spec(raw: str, context: str) -> list[dict[str, Any]]:
    spec = raw.strip()
    if not spec:
        raise CatalogFormatError(f"Empty ingredients list in {context}")
    ingredients: list[dict[str, Any]] = []
    seen_items: set[str] = set()
    seen_wildcards: set[str] = set()
    for part in spec.split("|"):
        part = part.strip()
        if "," not in part:
            raise CatalogFormatError(f"Invalid ingredient token {part!r} in {context}")
        id_str, qty_str = part.split(",", 1)
        id_str = id_str.strip()
        qty = _parse_positive_int(qty_str, "ingredient_quantity", context)
        if not id_str:
            raise CatalogFormatError(f"Empty ingredient ID in {context}")
        if id_str == "0":
            if "0" in seen_wildcards:
                raise CatalogFormatError(f"Duplicate wildcard ingredient '0' in {context}")
            seen_wildcards.add("0")
            ingredients.append(
                {
                    "kind": "wildcard_any_ingredient",
                    "item_id": None,
                    "wildcard_code": "0",
                    "quantity": qty,
                }
            )
        else:
            if id_str in seen_items:
                raise CatalogFormatError(f"Duplicate ingredient {id_str!r} in {context}")
            seen_items.add(id_str)
            ingredients.append(
                {
                    "kind": "item",
                    "item_id": id_str,
                    "wildcard_code": None,
                    "quantity": qty,
                }
            )

    ingredients.sort(
        key=lambda x: (
            0 if x["kind"] == "item" else 1,
            x["item_id"] or "",
            x["wildcard_code"] or "",
        )
    )
    return ingredients


def _assign_canonical_recipe_ids(raw_recipes: list[dict[str, Any]]) -> list[dict[str, Any]]:
    """Assign deterministic recipe IDs for numbered and unnumbered recipes."""
    numbered: list[dict[str, Any]] = []
    unnumbered_groups: dict[tuple[str, str], list[dict[str, Any]]] = defaultdict(list)

    for rec in raw_recipes:
        if rec["source_recipe_no"] is not None:
            rec_id = f"{rec['method']}:{rec['output_item_id']}:no_{rec['source_recipe_no']}"
            rec["id"] = rec_id
            numbered.append(rec)
        else:
            unnumbered_groups[(rec["method"], rec["output_item_id"])].append(rec)

    final_recipes = list(numbered)
    for (method, output_id), group in sorted(unnumbered_groups.items()):
        group.sort(
            key=lambda r: (
                r["output_quantity"],
                tuple(
                    (
                        ing["kind"],
                        ing["item_id"] or "",
                        ing["wildcard_code"] or "",
                        ing["quantity"],
                    )
                    for ing in r["ingredients"]
                ),
            )
        )
        for seq, rec in enumerate(group, start=1):
            rec["id"] = f"{method}:{output_id}:idx_{seq}"
            final_recipes.append(rec)

    final_recipes.sort(key=lambda r: r["id"])
    return final_recipes


class SourceAdapter(Protocol):
    def input_files(self, input_dir: Path) -> list[Path]: ...

    def load(
        self,
        input_dir: Path,
        *,
        catalog_id: str | None = None,
        catalog_version: str | None = None,
    ) -> tuple[dict[str, Any], dict[str, Any]]: ...


class XzonnTsvSourceAdapter:
    """Adapter for Xzonn/PokemonPokopiaDatabase TSV tables with pinned integrity baseline."""

    REQUIRED_FILES = ("item.txt", "item-placement.txt", "item-recipe.txt", "item-search.txt")

    def __init__(self, mode: str = "pinned") -> None:
        if mode not in ("pinned", "fixture"):
            raise CatalogFormatError(f"Unsupported xzonn mode: {mode!r}")
        self.mode = mode

    def input_files(self, input_dir: Path) -> list[Path]:
        return [input_dir / name for name in self.REQUIRED_FILES]

    def load(
        self,
        input_dir: Path,
        *,
        catalog_id: str | None = None,
        catalog_version: str | None = None,
    ) -> tuple[dict[str, Any], dict[str, Any]]:
        if not input_dir.is_dir():
            raise CatalogIOError(f"Input directory does not exist: {input_dir.name}")

        texts: dict[str, str] = {}
        digests: dict[str, str] = {}
        for filename in self.REQUIRED_FILES:
            path = input_dir / filename
            text, sha256 = _normalize_utf8_lf(path)
            texts[filename] = text
            digests[filename] = sha256

        # Parse strictly first or verify pinned SHA-256 + exact record counts
        item_rows = _parse_strict_tsv(texts["item.txt"], "item.txt", XZONN_ITEM_EXPECTED_COLUMNS)
        placement_rows = _parse_strict_tsv(
            texts["item-placement.txt"], "item-placement.txt", XZONN_PLACEMENT_EXPECTED_COLUMNS
        )
        recipe_rows = _parse_strict_tsv(
            texts["item-recipe.txt"], "item-recipe.txt", XZONN_RECIPE_EXPECTED_COLUMNS
        )
        search_rows = _parse_strict_tsv(
            texts["item-search.txt"], "item-search.txt", XZONN_SEARCH_EXPECTED_COLUMNS
        )

        if len(search_rows) > 1:
            raise CatalogFormatError(
                f"item-search.txt expected at most 1 data row, got {len(search_rows)}"
            )
        unsearchable_ids: set[str] = set()
        for row_idx, row in search_rows:
            for token in row["不可搜索的方块"].split("|"):
                token = token.strip()
                if not token:
                    raise CatalogFormatError(f"Empty ID token in item-search.txt line {row_idx}")
                unsearchable_ids.add(token)

        if self.mode == "pinned":
            actual_counts = {
                "item.txt": len(item_rows),
                "item-placement.txt": len(placement_rows),
                "item-recipe.txt": len(recipe_rows),
                "item-search.txt": len(search_rows),
            }
            for filename, baseline in PINNED_XZONN_BASELINES.items():
                if actual_counts[filename] != baseline["record_count"]:
                    raise CatalogFormatError(
                        f"Pinned integrity check failed for {filename}: "
                        f"expected {baseline['record_count']} records, got {actual_counts[filename]}"
                    )
                if digests[filename] != baseline["sha256"]:
                    raise CatalogFormatError(
                        f"Pinned SHA-256 mismatch for {filename}: "
                        f"expected {baseline['sha256']}, got {digests[filename]}"
                    )
            if len(unsearchable_ids) != PINNED_XZONN_BASELINES["item-search.txt"]["distinct_ids"]:
                raise CatalogFormatError(
                    f"Pinned integrity check failed for item-search.txt distinct IDs: "
                    f"expected {PINNED_XZONN_BASELINES['item-search.txt']['distinct_ids']}, "
                    f"got {len(unsearchable_ids)}"
                )

        # Track excluded columns strictly by column name & non-empty row count (never cell values)
        excluded_column_counts = {col: 0 for col in XZONN_ITEM_EXCLUDED_COLUMNS}

        if self.mode == "pinned":
            source_obj: dict[str, Any] = {
                "source_id": "xzonn_pokopia_db",
                "name": "Xzonn/PokemonPokopiaDatabase (3.0.0 objective fields)",
                "license": PINNED_XZONN_LICENSE,
                "kind": "upstream_pinned",
                "upstream_repo": PINNED_XZONN_REPO,
                "upstream_commit": PINNED_XZONN_COMMIT,
                "attribution": "Xzonn (PokemonPokopiaDatabase, GPL-3.0)",
                "notes": "Objective build fields only; excluded columns dropped during ingestion.",
            }
            default_catalog_id = "pokopia-xzonn-3.0.0"
            default_catalog_version = f"3.0.0+{PINNED_XZONN_COMMIT}"
        else:
            source_obj = {
                "source_id": "xzonn_synthetic_fixture",
                "name": "Synthetic Xzonn TSV Structure Fixture",
                "license": "GPL-3.0-or-later",
                "kind": "synthetic_fixture",
                "upstream_repo": None,
                "upstream_commit": None,
                "attribution": "PokoLoom synthetic test fixture",
                "notes": "Synthetic minimal fixture for adapter validation only.",
            }
            default_catalog_id = "pokopia-xzonn-fixture"
            default_catalog_version = "0.0.0-fixture"

        source_id = source_obj["source_id"]
        source_license = source_obj["license"]

        # Parse item.txt using 6-column allowlist only
        items_meta: dict[str, dict[str, Any]] = {}
        for row_idx, row in item_rows:
            for col in XZONN_ITEM_EXCLUDED_COLUMNS:
                if row[col].strip() != "":
                    excluded_column_counts[col] += 1

            official_id = row["编号"].strip()
            name_zh = row["中文名"].strip()
            name_ja = row["日文名"].strip() or None
            name_en = row["英文名"].strip() or None
            category = row["分类"].strip() or None
            raw_tag = row["标签"].strip()
            tags = sorted({t.strip() for t in raw_tag.split("|") if t.strip()}) if raw_tag else []

            if not official_id:
                raise CatalogFormatError(f"Empty item 编号 at item.txt line {row_idx}")
            if official_id in items_meta:
                raise CatalogFormatError(f"Duplicate item ID {official_id!r} in item.txt")
            if not name_zh:
                raise CatalogFormatError(f"Empty 中文名 for item {official_id!r} in item.txt")

            items_meta[official_id] = {
                "id": official_id,
                "official_id": official_id,
                "names": {"zh": name_zh, "ja": name_ja, "en": name_en},
                "disambiguation": None,
                "category": category,
                "tags": tags,
                "asset_key": f"pokopia:item/{official_id}",
                "searchable": official_id not in unsearchable_ids,
                "provenance": {
                    "source_id": source_id,
                    "source_record_id": f"item:{official_id}",
                    "license": source_license,
                },
                "unknown_fields": {},
            }

        # Parse item-placement.txt
        placement_by_id: dict[str, dict[str, Any]] = {}
        for row_idx, row in placement_rows:
            pid = row["道具"].strip()
            if not pid:
                raise CatalogFormatError(f"Empty 道具 ID at item-placement.txt line {row_idx}")
            if pid in placement_by_id:
                raise CatalogFormatError(f"Duplicate placement ID {pid!r} in item-placement.txt")
            if pid not in items_meta:
                raise CatalogFormatError(
                    f"Placement ID {pid!r} not found in item.txt (item-placement.txt line {row_idx})"
                )

            dims = parse_dimensions(row["尺寸"])
            footprint = _parse_positive_int(row["占地"], "占地", f"item-placement.txt line {row_idx}")
            if footprint != dims["width"] * dims["depth"]:
                raise CatalogFormatError(
                    f"Footprint mismatch for {pid!r}: footprint_cells does not equal width * depth"
                )

            paint_parts = _parse_int_parts(row["上色"], "上色", f"item-placement.txt line {row_idx}")
            pattern_parts = _parse_int_parts(row["彩绘"], "彩绘", f"item-placement.txt line {row_idx}")
            linking_raw = row["拼接"].strip()
            if linking_raw not in ("0", "1"):
                raise CatalogFormatError(
                    f"Invalid 拼接 value {linking_raw!r} at item-placement.txt line {row_idx}"
                )

            category = items_meta[pid]["category"]
            # Fail-Closed conservative mapping: Xzonn lacks install_type and rotation permission
            if category == "套组":
                placement_support = {
                    "auto_build_supported": False,
                    "install_type": "multi_part_set",
                    "unsupported_reason": "multi_part_set_requires_manual_assembly",
                }
            else:
                placement_support = {
                    "auto_build_supported": False,
                    "install_type": "unknown",
                    "unsupported_reason": "install_type_and_rotation_unverified",
                }

            placement_by_id[pid] = {
                "dimensions": dims,
                "footprint_cells": footprint,
                "rotation": compute_rotation(dims, "unknown"),
                "paint_parts": paint_parts,
                "pattern_parts": pattern_parts,
                "linking": {"adjustable": linking_raw == "1"},
                "placement_support": placement_support,
                "collision_solid": None,
                "terrain_class": None,
                "building_dimensions": None,
                "verification": {"level": "upstream_static", "notes": None},
            }

        # Parse item-recipe.txt
        raw_recipes: list[dict[str, Any]] = []
        # Keep provenance based on logical records; diagnostics use physical lines.
        for record_idx, (row_idx, row) in enumerate(recipe_rows, start=2):
            out_id = row["道具编号"].strip()
            method_code = row["方式"].strip()
            recipe_no_raw = row["配方编号"].strip()
            output_qty = _parse_positive_int(
                row["产出数量"], "产出数量", f"item-recipe.txt line {row_idx}"
            )
            if method_code not in XZONN_METHOD_MAP:
                raise CatalogFormatError(
                    f"Unknown recipe method code {method_code!r} at item-recipe.txt line {row_idx}"
                )
            method = XZONN_METHOD_MAP[method_code]
            source_recipe_no = recipe_no_raw or None
            ingredients = _parse_ingredients_spec(
                row["材料"], f"item-recipe.txt line {row_idx}"
            )
            raw_recipes.append(
                {
                    "id": "",
                    "method": method,
                    "source_recipe_no": source_recipe_no,
                    "output_item_id": out_id,
                    "output_quantity": output_qty,
                    "ingredients": ingredients,
                    "provenance": {
                        "source_id": source_id,
                        "source_record_id": f"recipe:{method}:{out_id}:{source_recipe_no or f'row_{record_idx}'}",
                        "license": source_license,
                    },
                    "unknown_fields": {},
                }
            )

        recipes = _assign_canonical_recipe_ids(raw_recipes)

        recipe_ids_by_output: dict[str, list[str]] = defaultdict(list)
        for rec in recipes:
            recipe_ids_by_output[rec["output_item_id"]].append(rec["id"])

        placeables: list[dict[str, Any]] = []
        items: list[dict[str, Any]] = []
        for oid in sorted(items_meta):
            base = items_meta[oid]
            rids = sorted(recipe_ids_by_output.get(oid, ()))
            if oid in placement_by_id:
                p_entry = dict(base)
                p_entry.update(placement_by_id[oid])
                p_entry["recipe_ids"] = rids
                p_entry["acquisition_status"] = "craftable" if rids else "external_or_unmapped"
                placeables.append(p_entry)
            else:
                i_entry = dict(base)
                i_entry["recipe_ids"] = rids
                i_entry["acquisition_status"] = "craftable" if rids else "external_or_unmapped"
                items.append(i_entry)

        catalog = {
            "schema_version": SCHEMA_VERSION,
            "catalog_id": catalog_id or default_catalog_id,
            "catalog_version": catalog_version or default_catalog_version,
            "geometry_authority": GEOMETRY_AUTHORITY,
            "coordinate_system": COORDINATE_SYSTEM,
            "sources": [source_obj],
            "placeables": placeables,
            "items": items,
            "recipes": recipes,
        }
        adapter_meta = {
            "adapter": "xzonn_tsv",
            "xzonn_mode": self.mode,
            "excluded_columns": excluded_column_counts,
        }
        return catalog, adapter_meta


class LocalCsvSourceAdapter:
    """Adapter for PokoLoom's original sample CSV source format."""

    REQUIRED_FILES = ("source.json", "items.csv", "placeables.csv", "recipes.csv")

    def input_files(self, input_dir: Path) -> list[Path]:
        return [input_dir / name for name in self.REQUIRED_FILES]

    def load(
        self,
        input_dir: Path,
        *,
        catalog_id: str | None = None,
        catalog_version: str | None = None,
    ) -> tuple[dict[str, Any], dict[str, Any]]:
        if not input_dir.is_dir():
            raise CatalogIOError(f"Input directory does not exist: {input_dir.name}")

        manifest = load_json_strict(input_dir / "source.json")
        if not isinstance(manifest, dict):
            raise CatalogFormatError("source.json must be a JSON object")

        allowed_manifest_keys = {
            "catalog_id",
            "catalog_version",
            "source_id",
            "name",
            "license",
            "kind",
            "upstream_repo",
            "upstream_commit",
            "attribution",
            "notes",
        }
        unexpected_keys = sorted(set(manifest.keys()) - allowed_manifest_keys)
        if unexpected_keys:
            raise CatalogFormatError(f"Unexpected keys in source.json: {unexpected_keys}")

        required_manifest_keys = ("catalog_id", "catalog_version", "source_id", "name", "license", "kind")
        for key in required_manifest_keys:
            if not isinstance(manifest.get(key), str) or not manifest[key].strip():
                raise CatalogFormatError(f"Missing or empty {key!r} in source.json")
        if manifest["kind"] not in ALLOWED_SOURCE_KINDS:
            raise CatalogFormatError(f"Invalid source kind in source.json: {manifest['kind']!r}")
        if manifest["kind"] != "original_sample":
            raise CatalogFormatError(
                f"LocalCsvSourceAdapter only permits kind='original_sample', "
                f"got {manifest['kind']!r} (upstream_pinned identity requires pinned adapter verification)"
            )
        source_obj: dict[str, Any] = {
            "source_id": manifest["source_id"],
            "name": manifest["name"],
            "license": manifest["license"],
            "kind": manifest["kind"],
            "upstream_repo": manifest.get("upstream_repo"),
            "upstream_commit": manifest.get("upstream_commit"),
            "attribution": manifest.get("attribution"),
            "notes": manifest.get("notes"),
        }
        validate_source_identity(source_obj, "source.json")
        source_id = source_obj["source_id"]
        source_license = source_obj["license"]

        item_rows = _parse_strict_csv(input_dir / "items.csv", LOCAL_ITEMS_COLUMNS)
        placeable_rows = _parse_strict_csv(input_dir / "placeables.csv", LOCAL_PLACEABLES_COLUMNS)
        recipe_rows = _parse_strict_csv(input_dir / "recipes.csv", LOCAL_RECIPES_COLUMNS)

        raw_recipes: list[dict[str, Any]] = []
        for idx, row in enumerate(recipe_rows, start=2):
            method = row["method"].strip()
            if method not in ALLOWED_RECIPE_METHODS:
                raise CatalogFormatError(f"Invalid recipe method {method!r} in recipes.csv line {idx}")
            out_id = row["output_item_id"].strip()
            if not out_id:
                raise CatalogFormatError(f"Empty output_item_id in recipes.csv line {idx}")
            source_recipe_no = row["source_recipe_no"].strip() or None
            output_qty = _parse_positive_int(
                row["output_quantity"], "output_quantity", f"recipes.csv line {idx}"
            )
            ingredients = _parse_ingredients_spec(row["ingredients"], f"recipes.csv line {idx}")
            raw_recipes.append(
                {
                    "id": "",
                    "method": method,
                    "source_recipe_no": source_recipe_no,
                    "output_item_id": out_id,
                    "output_quantity": output_qty,
                    "ingredients": ingredients,
                    "provenance": {
                        "source_id": source_id,
                        "source_record_id": f"recipe:{method}:{out_id}:{source_recipe_no or f'row_{idx}'}",
                        "license": source_license,
                    },
                    "unknown_fields": {},
                }
            )

        recipes = _assign_canonical_recipe_ids(raw_recipes)
        recipe_ids_by_output: dict[str, list[str]] = defaultdict(list)
        for rec in recipes:
            recipe_ids_by_output[rec["output_item_id"]].append(rec["id"])

        items: list[dict[str, Any]] = []
        for idx, row in enumerate(item_rows, start=2):
            iid = row["id"].strip()
            oid = row["official_id"].strip()
            name_zh = row["name_zh"].strip()
            if not iid or not oid or not name_zh:
                raise CatalogFormatError(f"Missing id/official_id/name_zh in items.csv line {idx}")
            rids = sorted(recipe_ids_by_output.get(iid, ()))
            is_base = _parse_bool_strict(row["is_base_material"], "is_base_material", f"items.csv line {idx}")
            if rids:
                acq = "craftable"
            elif is_base:
                acq = "base_material"
            else:
                acq = "external_or_unmapped"
            tags = sorted({t.strip() for t in row["tags"].split("|") if t.strip()})
            items.append(
                {
                    "id": iid,
                    "official_id": oid,
                    "names": {
                        "zh": name_zh,
                        "ja": row["name_ja"].strip() or None,
                        "en": row["name_en"].strip() or None,
                    },
                    "disambiguation": row["disambiguation"].strip() or None,
                    "category": row["category"].strip() or None,
                    "tags": tags,
                    "asset_key": row["asset_key"].strip(),
                    "searchable": _parse_bool_strict(row["searchable"], "searchable", f"items.csv line {idx}"),
                    "recipe_ids": rids,
                    "acquisition_status": acq,
                    "provenance": {
                        "source_id": source_id,
                        "source_record_id": f"item:{iid}",
                        "license": source_license,
                    },
                    "unknown_fields": {},
                }
            )

        placeables: list[dict[str, Any]] = []
        for idx, row in enumerate(placeable_rows, start=2):
            pid = row["id"].strip()
            oid = row["official_id"].strip()
            name_zh = row["name_zh"].strip()
            if not pid or not oid or not name_zh:
                raise CatalogFormatError(f"Missing id/official_id/name_zh in placeables.csv line {idx}")
            dims = parse_dimensions(row["dimensions"])
            footprint = _parse_positive_int(
                row["footprint_cells"], "footprint_cells", f"placeables.csv line {idx}"
            )
            rot_mode = row["rotation_mode"].strip()
            if rot_mode not in ALLOWED_ROTATION_MODES:
                raise CatalogFormatError(f"Invalid rotation_mode {rot_mode!r} in placeables.csv line {idx}")
            install_type = row["install_type"].strip()
            if install_type not in ALLOWED_INSTALL_TYPES:
                raise CatalogFormatError(f"Invalid install_type {install_type!r} in placeables.csv line {idx}")
            auto_build = _parse_bool_strict(
                row["auto_build_supported"], "auto_build_supported", f"placeables.csv line {idx}"
            )
            unsupported_reason = row["unsupported_reason"].strip() or None

            terrain_class = row["terrain_class"].strip() or None
            if terrain_class is not None and terrain_class not in ALLOWED_TERRAIN_CLASSES:
                raise CatalogFormatError(
                    f"Invalid terrain_class {terrain_class!r} in placeables.csv line {idx}"
                )
            bdims_raw = row["building_dimensions"].strip()
            bdims = parse_dimensions(bdims_raw) if bdims_raw else None
            ver_level = row["verification_level"].strip()
            if ver_level not in ALLOWED_VERIFICATION_LEVELS:
                raise CatalogFormatError(
                    f"Invalid verification_level {ver_level!r} in placeables.csv line {idx}"
                )

            rids = sorted(recipe_ids_by_output.get(pid, ()))
            tags = sorted({t.strip() for t in row["tags"].split("|") if t.strip()})
            placeables.append(
                {
                    "id": pid,
                    "official_id": oid,
                    "names": {
                        "zh": name_zh,
                        "ja": row["name_ja"].strip() or None,
                        "en": row["name_en"].strip() or None,
                    },
                    "disambiguation": row["disambiguation"].strip() or None,
                    "category": row["category"].strip() or None,
                    "tags": tags,
                    "asset_key": row["asset_key"].strip(),
                    "dimensions": dims,
                    "footprint_cells": footprint,
                    "rotation": compute_rotation(dims, rot_mode),
                    "paint_parts": _parse_int_parts(
                        row["paint_parts"], "paint_parts", f"placeables.csv line {idx}"
                    ),
                    "pattern_parts": _parse_int_parts(
                        row["pattern_parts"], "pattern_parts", f"placeables.csv line {idx}"
                    ),
                    "linking": {
                        "adjustable": _parse_bool_strict(
                            row["linking_adjustable"],
                            "linking_adjustable",
                            f"placeables.csv line {idx}",
                        )
                    },
                    "placement_support": {
                        "auto_build_supported": auto_build,
                        "install_type": install_type,
                        "unsupported_reason": unsupported_reason,
                    },
                    "searchable": _parse_bool_strict(
                        row["searchable"], "searchable", f"placeables.csv line {idx}"
                    ),
                    "collision_solid": _parse_optional_bool(
                        row["collision_solid"], "collision_solid", f"placeables.csv line {idx}"
                    ),
                    "terrain_class": terrain_class,
                    "building_dimensions": bdims,
                    "verification": {
                        "level": ver_level,
                        "notes": row["verification_notes"].strip() or None,
                    },
                    "recipe_ids": rids,
                    "acquisition_status": "craftable" if rids else "external_or_unmapped",
                    "provenance": {
                        "source_id": source_id,
                        "source_record_id": f"placeable:{pid}",
                        "license": source_license,
                    },
                    "unknown_fields": {},
                }
            )

        placeables.sort(key=lambda x: x["id"])
        items.sort(key=lambda x: x["id"])

        catalog = {
            "schema_version": SCHEMA_VERSION,
            "catalog_id": catalog_id or manifest["catalog_id"],
            "catalog_version": catalog_version or manifest["catalog_version"],
            "geometry_authority": GEOMETRY_AUTHORITY,
            "coordinate_system": COORDINATE_SYSTEM,
            "sources": [source_obj],
            "placeables": placeables,
            "items": items,
            "recipes": recipes,
        }
        adapter_meta = {
            "adapter": "local_csv",
            "excluded_columns": {},
        }
        return catalog, adapter_meta
