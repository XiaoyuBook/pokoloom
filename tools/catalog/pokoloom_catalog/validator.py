"""Catalog integrity, geometry/permission closure, compliance redline, and warning validator."""

from __future__ import annotations

from collections import defaultdict
from dataclasses import dataclass, field
import re
from typing import Any, Mapping

from .models import (
    ALLOWED_INSTALL_TYPES,
    ALLOWED_RECIPE_METHODS,
    ALLOWED_ROTATION_MODES,
    ALLOWED_SOURCE_KINDS,
    ALLOWED_TERRAIN_CLASSES,
    ALLOWED_VERIFICATION_LEVELS,
    ASSET_KEY_RE,
    COORDINATE_SYSTEM,
    GEOMETRY_AUTHORITY,
    SCHEMA_VERSION,
    CatalogComplianceError,
    CatalogFormatError,
    compute_rotation,
    is_strict_positive_int,
)

_FORBIDDEN_CONTENT_RE = re.compile(
    r"https?://|\.(?:png|jpe?g|webp|gif|svg|bmp|ico|glb|gltf|obj|fbx|dae|mp4|webm|wav|mp3|ogg)\b",
    re.IGNORECASE,
)

_TOP_LEVEL_KEYS = frozenset(
    (
        "schema_version",
        "catalog_id",
        "catalog_version",
        "geometry_authority",
        "coordinate_system",
        "sources",
        "placeables",
        "items",
        "recipes",
    )
)


@dataclass
class ValidationReport:
    warnings: list[dict[str, Any]] = field(default_factory=list)
    summary: dict[str, Any] = field(default_factory=dict)

    def to_dict(self) -> dict[str, Any]:
        counts: dict[str, int] = defaultdict(int)
        for w in self.warnings:
            counts[w["code"]] += 1
        return {
            "summary": self.summary,
            "warning_counts": {k: counts[k] for k in sorted(counts)},
            "warnings": self.warnings,
        }


def _scan_redline_strings(obj: Any, path: str = "$") -> None:
    if isinstance(obj, str):
        if _FORBIDDEN_CONTENT_RE.search(obj):
            raise CatalogComplianceError(
                f"Redline compliance violation at {path}: URL or media file reference is forbidden"
            )
    elif isinstance(obj, dict):
        for k, v in obj.items():
            _scan_redline_strings(v, f"{path}.{k}")
    elif isinstance(obj, list):
        for i, v in enumerate(obj):
            _scan_redline_strings(v, f"{path}[{i}]")


def _validate_unknown_fields(uf: Any, context: str) -> None:
    if not isinstance(uf, dict):
        raise CatalogFormatError(f"unknown_fields must be an object in {context}")
    for key, val in uf.items():
        if not isinstance(key, str) or not key:
            raise CatalogFormatError(f"Invalid unknown_fields key in {context}")
        if isinstance(val, list):
            for elem in val:
                if not isinstance(elem, (str, int, float, bool, type(None))):
                    raise CatalogFormatError(f"Non-scalar list item in unknown_fields.{key} ({context})")
        elif not isinstance(val, (str, int, float, bool, type(None))):
            raise CatalogFormatError(f"Non-scalar value in unknown_fields.{key} ({context})")


def _validate_provenance(prov: Any, sources_by_id: Mapping[str, dict[str, Any]], context: str) -> None:
    if not isinstance(prov, dict):
        raise CatalogFormatError(f"provenance must be an object in {context}")
    if set(prov.keys()) != {"source_id", "source_record_id", "license"}:
        raise CatalogFormatError(f"Invalid provenance keys in {context}")
    sid = prov["source_id"]
    if not isinstance(sid, str) or sid not in sources_by_id:
        raise CatalogFormatError(f"Unregistered provenance.source_id {sid!r} in {context}")
    if not isinstance(prov["source_record_id"], str) or not prov["source_record_id"]:
        raise CatalogFormatError(f"Empty provenance.source_record_id in {context}")
    if prov["license"] != sources_by_id[sid]["license"]:
        raise CatalogComplianceError(
            f"Provenance license mismatch in {context}: "
            f"entry has {prov['license']!r}, source {sid!r} declares {sources_by_id[sid]['license']!r}"
        )


def _validate_names(names: Any, context: str) -> None:
    if not isinstance(names, dict) or set(names.keys()) != {"zh", "ja", "en"}:
        raise CatalogFormatError(f"Invalid names object in {context}")
    if not isinstance(names["zh"], str) or not names["zh"].strip():
        raise CatalogFormatError(f"names.zh must be a non-empty string in {context}")
    for lang in ("ja", "en"):
        val = names[lang]
        if val is not None and (not isinstance(val, str) or not val.strip()):
            raise CatalogFormatError(f"names.{lang} must be null or non-empty string in {context}")


def _validate_asset_key(asset_key: Any, context: str) -> None:
    if not isinstance(asset_key, str) or not ASSET_KEY_RE.match(asset_key):
        raise CatalogComplianceError(f"Invalid asset_key {asset_key!r} in {context}")


def _validate_dimensions_obj(dims: Any, context: str) -> dict[str, int]:
    if not isinstance(dims, dict) or set(dims.keys()) != {"width", "height", "depth"}:
        raise CatalogFormatError(f"Invalid dimensions object in {context}")
    for axis in ("width", "height", "depth"):
        if not is_strict_positive_int(dims[axis]):
            raise CatalogFormatError(f"Invalid dimensions.{axis} in {context}: {dims[axis]!r}")
    return dims


def _detect_recipe_cycles(recipes: list[dict[str, Any]]) -> list[list[str]]:
    """Find directed cycles in the item-to-ingredient recipe graph (deterministic)."""
    adj: dict[str, set[str]] = defaultdict(set)
    for rec in recipes:
        out_id = rec["output_item_id"]
        for ing in rec["ingredients"]:
            if ing["kind"] == "item" and ing["item_id"] is not None:
                adj[out_id].add(ing["item_id"])

    cycles: set[tuple[str, ...]] = set()
    state: dict[str, int] = {}  # 0/absent=unvisited, 1=visiting, 2=done
    path: list[str] = []

    def dfs(node: str) -> None:
        state[node] = 1
        path.append(node)
        for nxt in sorted(adj.get(node, ())):
            st = state.get(nxt, 0)
            if st == 1:
                idx = path.index(nxt)
                cyc = path[idx:]
                # Canonicalize rotation of cycle starting from smallest ID
                min_pos = min(range(len(cyc)), key=lambda i: cyc[i])
                canon = tuple(cyc[min_pos:] + cyc[:min_pos])
                cycles.add(canon)
            elif st == 0:
                dfs(nxt)
        path.pop()
        state[node] = 2

    for node in sorted(adj):
        if state.get(node, 0) == 0:
            dfs(node)

    return [list(c) for c in sorted(cycles)]


def validate_catalog(catalog: Mapping[str, Any]) -> ValidationReport:
    """Validate structural integrity, geometry/permission invariants, and compliance redlines."""
    if not isinstance(catalog, Mapping):
        raise CatalogFormatError("Catalog root must be a JSON object")

    keys = set(catalog.keys())
    if keys != _TOP_LEVEL_KEYS:
        missing = sorted(_TOP_LEVEL_KEYS - keys)
        extra = sorted(keys - _TOP_LEVEL_KEYS)
        raise CatalogFormatError(f"Invalid top-level keys (missing={missing}, extra={extra})")

    if catalog["schema_version"] != SCHEMA_VERSION:
        raise CatalogFormatError(
            f"Unsupported schema_version: {catalog['schema_version']!r} (expected {SCHEMA_VERSION!r})"
        )
    if catalog["geometry_authority"] != GEOMETRY_AUTHORITY:
        raise CatalogFormatError(
            f"geometry_authority must be {GEOMETRY_AUTHORITY!r}, got {catalog['geometry_authority']!r}"
        )
    if catalog["coordinate_system"] != COORDINATE_SYSTEM:
        raise CatalogFormatError("coordinate_system does not match standard PokoLoom coordinate system")
    if not isinstance(catalog["catalog_id"], str) or not catalog["catalog_id"].strip():
        raise CatalogFormatError("catalog_id must be a non-empty string")
    if not isinstance(catalog["catalog_version"], str) or not catalog["catalog_version"].strip():
        raise CatalogFormatError("catalog_version must be a non-empty string")

    # Sources
    sources = catalog["sources"]
    if not isinstance(sources, list) or not sources:
        raise CatalogFormatError("sources must be a non-empty list")
    sources_by_id: dict[str, dict[str, Any]] = {}
    for idx, src in enumerate(sources):
        if not isinstance(src, dict):
            raise CatalogFormatError(f"sources[{idx}] must be an object")
        sid = src.get("source_id")
        if not isinstance(sid, str) or not sid:
            raise CatalogFormatError(f"sources[{idx}].source_id must be non-empty")
        if sid in sources_by_id:
            raise CatalogFormatError(f"Duplicate source_id: {sid!r}")
        if src.get("kind") not in ALLOWED_SOURCE_KINDS:
            raise CatalogFormatError(f"Invalid sources[{idx}].kind: {src.get('kind')!r}")
        if not isinstance(src.get("license"), str) or not src["license"].strip():
            raise CatalogFormatError(f"Invalid sources[{idx}].license")
        sources_by_id[sid] = src

    placeables = catalog["placeables"]
    items = catalog["items"]
    recipes = catalog["recipes"]
    if not isinstance(placeables, list) or not isinstance(items, list) or not isinstance(recipes, list):
        raise CatalogFormatError("placeables, items, and recipes must be lists")

    # Global unique ID and official_id namespace across placeables U items
    all_entries: dict[str, dict[str, Any]] = {}
    seen_official_ids: set[str] = set()
    warnings: list[dict[str, Any]] = []
    zh_name_to_ids: dict[str, list[str]] = defaultdict(list)

    # Validate placeables
    for idx, p in enumerate(placeables):
        ctx = f"placeables[{idx}]"
        if not isinstance(p, dict):
            raise CatalogFormatError(f"{ctx} must be an object")
        pid = p.get("id")
        oid = p.get("official_id")
        if not isinstance(pid, str) or not pid:
            raise CatalogFormatError(f"{ctx}.id must be a non-empty string")
        if not isinstance(oid, str) or not oid:
            raise CatalogFormatError(f"{ctx}.official_id must be a non-empty string")
        if pid in all_entries:
            raise CatalogFormatError(f"Duplicate global id {pid!r}")
        if oid in seen_official_ids:
            raise CatalogFormatError(f"Duplicate global official_id {oid!r}")
        all_entries[pid] = p
        seen_official_ids.add(oid)

        _validate_names(p.get("names"), f"{ctx}({pid})")
        _validate_asset_key(p.get("asset_key"), f"{ctx}({pid})")
        _validate_provenance(p.get("provenance"), sources_by_id, f"{ctx}({pid})")
        _validate_unknown_fields(p.get("unknown_fields"), f"{ctx}({pid})")

        dims = _validate_dimensions_obj(p.get("dimensions"), f"{ctx}({pid})")
        fp = p.get("footprint_cells")
        if not is_strict_positive_int(fp) or fp != dims["width"] * dims["depth"]:
            raise CatalogFormatError(
                f"footprint_cells mismatch in {ctx}({pid}): expected {dims['width'] * dims['depth']}, got {fp!r}"
            )

        rot = p.get("rotation")
        if not isinstance(rot, dict) or set(rot.keys()) != {"mode", "allowed_rotations", "bounds_by_deg"}:
            raise CatalogFormatError(f"Invalid rotation object in {ctx}({pid})")
        mode = rot["mode"]
        if mode not in ALLOWED_ROTATION_MODES:
            raise CatalogFormatError(f"Invalid rotation.mode {mode!r} in {ctx}({pid})")
        expected_rot = compute_rotation(dims, mode)
        if rot["allowed_rotations"] != expected_rot["allowed_rotations"]:
            raise CatalogFormatError(
                f"rotation.allowed_rotations mismatch in {ctx}({pid}): "
                f"expected {expected_rot['allowed_rotations']!r}, got {rot['allowed_rotations']!r}"
            )
        if rot["bounds_by_deg"] != expected_rot["bounds_by_deg"]:
            raise CatalogFormatError(f"rotation.bounds_by_deg mismatch in {ctx}({pid})")

        for part_field in ("paint_parts", "pattern_parts"):
            parts = p.get(part_field)
            if not isinstance(parts, list) or not all(is_strict_positive_int(x) for x in parts):
                raise CatalogFormatError(f"{part_field} must be a list of positive ints in {ctx}({pid})")
            if parts != sorted(set(parts)):
                raise CatalogFormatError(f"{part_field} must be sorted and unique in {ctx}({pid})")

        linking = p.get("linking")
        if not isinstance(linking, dict) or set(linking.keys()) != {"adjustable"} or not isinstance(linking["adjustable"], bool):
            raise CatalogFormatError(f"Invalid linking object in {ctx}({pid})")

        # Fail-Closed placement_support closure rules
        ps = p.get("placement_support")
        if not isinstance(ps, dict) or set(ps.keys()) != {"auto_build_supported", "install_type", "unsupported_reason"}:
            raise CatalogFormatError(f"Invalid placement_support in {ctx}({pid})")
        install_type = ps["install_type"]
        auto_build = ps["auto_build_supported"]
        reason = ps["unsupported_reason"]
        if install_type not in ALLOWED_INSTALL_TYPES or not isinstance(auto_build, bool):
            raise CatalogFormatError(f"Invalid placement_support values in {ctx}({pid})")

        if auto_build:
            if install_type != "ground_standard":
                raise CatalogFormatError(
                    f"Fail-Closed violation in {ctx}({pid}): auto_build_supported=true requires "
                    f"install_type='ground_standard', got {install_type!r}"
                )
            if mode == "unknown" or not rot["allowed_rotations"]:
                raise CatalogFormatError(
                    f"Fail-Closed violation in {ctx}({pid}): auto_build_supported=true requires "
                    f"known rotation.mode and non-empty allowed_rotations"
                )
            if reason is not None:
                raise CatalogFormatError(
                    f"unsupported_reason must be null when auto_build_supported=true in {ctx}({pid})"
                )
        else:
            if not isinstance(reason, str) or not reason.strip():
                raise CatalogFormatError(
                    f"unsupported_reason must be a non-empty string when auto_build_supported=false in {ctx}({pid})"
                )

        if not isinstance(p.get("searchable"), bool):
            raise CatalogFormatError(f"searchable must be boolean in {ctx}({pid})")
        if p.get("collision_solid") is not None and not isinstance(p["collision_solid"], bool):
            raise CatalogFormatError(f"collision_solid must be boolean or null in {ctx}({pid})")
        if p.get("terrain_class") is not None and p["terrain_class"] not in ALLOWED_TERRAIN_CLASSES:
            raise CatalogFormatError(f"Invalid terrain_class in {ctx}({pid})")
        if p.get("building_dimensions") is not None:
            _validate_dimensions_obj(p["building_dimensions"], f"{ctx}({pid}).building_dimensions")

        ver = p.get("verification")
        if not isinstance(ver, dict) or set(ver.keys()) != {"level", "notes"}:
            raise CatalogFormatError(f"Invalid verification object in {ctx}({pid})")
        if ver["level"] not in ALLOWED_VERIFICATION_LEVELS:
            raise CatalogFormatError(f"Invalid verification.level in {ctx}({pid})")

        rids = p.get("recipe_ids")
        if not isinstance(rids, list) or rids != sorted(set(rids)):
            raise CatalogFormatError(f"recipe_ids must be sorted unique strings in {ctx}({pid})")
        expected_acq = "craftable" if rids else "external_or_unmapped"
        if p.get("acquisition_status") != expected_acq:
            raise CatalogFormatError(
                f"acquisition_status mismatch in {ctx}({pid}): expected {expected_acq!r}, got {p.get('acquisition_status')!r}"
            )

        zh_name_to_ids[p["names"]["zh"]].append(pid)
        if p["names"]["ja"] is None or p["names"]["en"] is None:
            missing_langs = [lang for lang in ("ja", "en") if p["names"][lang] is None]
            warnings.append(
                {"code": "MISSING_TRANSLATION", "item_id": pid, "missing_languages": missing_langs}
            )
        if not rids:
            warnings.append({"code": "NO_RECIPE", "item_id": pid, "entry_type": "placeable"})

    # Validate items
    for idx, item in enumerate(items):
        ctx = f"items[{idx}]"
        if not isinstance(item, dict):
            raise CatalogFormatError(f"{ctx} must be an object")
        iid = item.get("id")
        oid = item.get("official_id")
        if not isinstance(iid, str) or not iid:
            raise CatalogFormatError(f"{ctx}.id must be a non-empty string")
        if not isinstance(oid, str) or not oid:
            raise CatalogFormatError(f"{ctx}.official_id must be a non-empty string")
        if iid in all_entries:
            raise CatalogFormatError(f"Duplicate global id {iid!r}")
        if oid in seen_official_ids:
            raise CatalogFormatError(f"Duplicate global official_id {oid!r}")
        all_entries[iid] = item
        seen_official_ids.add(oid)

        _validate_names(item.get("names"), f"{ctx}({iid})")
        _validate_asset_key(item.get("asset_key"), f"{ctx}({iid})")
        _validate_provenance(item.get("provenance"), sources_by_id, f"{ctx}({iid})")
        _validate_unknown_fields(item.get("unknown_fields"), f"{ctx}({iid})")

        if not isinstance(item.get("searchable"), bool):
            raise CatalogFormatError(f"searchable must be boolean in {ctx}({iid})")
        rids = item.get("recipe_ids")
        if not isinstance(rids, list) or rids != sorted(set(rids)):
            raise CatalogFormatError(f"recipe_ids must be sorted unique strings in {ctx}({iid})")
        acq = item.get("acquisition_status")
        if rids:
            if acq != "craftable":
                raise CatalogFormatError(f"acquisition_status must be 'craftable' in {ctx}({iid})")
        else:
            if acq not in ("base_material", "external_or_unmapped"):
                raise CatalogFormatError(f"Invalid acquisition_status {acq!r} in {ctx}({iid})")
            if acq == "external_or_unmapped":
                warnings.append({"code": "NO_RECIPE", "item_id": iid, "entry_type": "item"})

        zh_name_to_ids[item["names"]["zh"]].append(iid)
        if item["names"]["ja"] is None or item["names"]["en"] is None:
            missing_langs = [lang for lang in ("ja", "en") if item["names"][lang] is None]
            warnings.append(
                {"code": "MISSING_TRANSLATION", "item_id": iid, "missing_languages": missing_langs}
            )

    # Validate recipes and bidirectional recipe_ids consistency
    seen_recipe_ids: set[str] = set()
    recipes_by_output: dict[str, list[str]] = defaultdict(list)

    for idx, rec in enumerate(recipes):
        ctx = f"recipes[{idx}]"
        if not isinstance(rec, dict):
            raise CatalogFormatError(f"{ctx} must be an object")
        rid = rec.get("id")
        if not isinstance(rid, str) or not rid:
            raise CatalogFormatError(f"{ctx}.id must be a non-empty string")
        if rid in seen_recipe_ids:
            raise CatalogFormatError(f"Duplicate recipe id {rid!r}")
        seen_recipe_ids.add(rid)

        if rec.get("method") not in ALLOWED_RECIPE_METHODS:
            raise CatalogFormatError(f"Invalid recipe.method in {ctx}({rid})")
        out_id = rec.get("output_item_id")
        if not isinstance(out_id, str) or out_id not in all_entries:
            raise CatalogFormatError(f"Dangling recipe.output_item_id {out_id!r} in {ctx}({rid})")
        if not is_strict_positive_int(rec.get("output_quantity")):
            raise CatalogFormatError(f"Invalid output_quantity in {ctx}({rid})")

        _validate_provenance(rec.get("provenance"), sources_by_id, f"{ctx}({rid})")
        _validate_unknown_fields(rec.get("unknown_fields"), f"{ctx}({rid})")

        ings = rec.get("ingredients")
        if not isinstance(ings, list) or not ings:
            raise CatalogFormatError(f"ingredients must be a non-empty list in {ctx}({rid})")
        seen_ing_items: set[str] = set()
        seen_ing_wildcards: set[str] = set()
        for ing_idx, ing in enumerate(ings):
            ictx = f"{ctx}({rid}).ingredients[{ing_idx}]"
            if not isinstance(ing, dict) or set(ing.keys()) != {"kind", "item_id", "wildcard_code", "quantity"}:
                raise CatalogFormatError(f"Invalid ingredient object in {ictx}")
            if not is_strict_positive_int(ing["quantity"]):
                raise CatalogFormatError(f"Invalid ingredient quantity in {ictx}")
            kind = ing["kind"]
            if kind == "item":
                iid = ing["item_id"]
                if not isinstance(iid, str) or iid not in all_entries:
                    raise CatalogFormatError(f"Dangling ingredient item_id {iid!r} in {ictx}")
                if ing["wildcard_code"] is not None:
                    raise CatalogFormatError(f"wildcard_code must be null for kind='item' in {ictx}")
                if iid in seen_ing_items:
                    raise CatalogFormatError(f"Duplicate ingredient item_id {iid!r} in {ctx}({rid})")
                seen_ing_items.add(iid)
            elif kind == "wildcard_any_ingredient":
                if ing["item_id"] is not None or ing["wildcard_code"] != "0":
                    raise CatalogFormatError(
                        f"wildcard_any_ingredient requires item_id=null and wildcard_code='0' in {ictx}"
                    )
                if "0" in seen_ing_wildcards:
                    raise CatalogFormatError(f"Duplicate wildcard_code '0' in {ctx}({rid})")
                seen_ing_wildcards.add("0")
                warnings.append(
                    {"code": "WILDCARD_INGREDIENT", "recipe_id": rid, "wildcard_code": "0"}
                )
            else:
                raise CatalogFormatError(f"Invalid ingredient kind {kind!r} in {ictx}")

        recipes_by_output[out_id].append(rid)

    # Bidirectional recipe_ids check
    for eid, entry in all_entries.items():
        expected_rids = sorted(recipes_by_output.get(eid, ()))
        if entry["recipe_ids"] != expected_rids:
            raise CatalogFormatError(
                f"Bidirectional recipe_ids mismatch for {eid!r}: "
                f"entry has {entry['recipe_ids']!r}, recipes reference {expected_rids!r}"
            )

    # Duplicate zh names warning
    for zh_name in sorted(zh_name_to_ids):
        ids = sorted(zh_name_to_ids[zh_name])
        if len(ids) > 1:
            warnings.append({"code": "DUPLICATE_NAME", "name_zh": zh_name, "item_ids": ids})

    # Recipe cycle warning
    for cycle in _detect_recipe_cycles(recipes):
        warnings.append({"code": "RECIPE_CYCLE_DETECTED", "cycle": cycle})

    # Redline compliance scan across entire catalog payload
    _scan_redline_strings(catalog)

    warnings.sort(key=lambda w: (w["code"], str(w.get("item_id") or w.get("recipe_id") or w.get("name_zh") or w.get("cycle"))))

    summary = {
        "sources": len(sources),
        "placeables": len(placeables),
        "items": len(items),
        "recipes": len(recipes),
        "auto_build_supported_placeables": sum(
            1 for p in placeables if p["placement_support"]["auto_build_supported"]
        ),
    }
    return ValidationReport(warnings=warnings, summary=summary)
