"""Catalog integrity, schema alignment, geometry/permission closure, compliance redline, and warning validator."""

from __future__ import annotations

from collections import defaultdict
from dataclasses import dataclass, field
import math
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
    CATALOG_ID_RE,
    COORDINATE_SYSTEM,
    GEOMETRY_AUTHORITY,
    SCHEMA_VERSION,
    CatalogComplianceError,
    CatalogFormatError,
    compute_rotation,
    is_strict_positive_int,
    validate_source_identity,
)

_FORBIDDEN_CONTENT_RE = re.compile(
    r"https?://|\.(?:png|jpe?g|webp|gif|svg|bmp|ico|glb|gltf|obj|fbx|dae|mp4|webm|wav|mp3|ogg)\b",
    re.IGNORECASE,
)

# Tool-side static allowlist for unknown_fields per source kind (empty until explicitly authorized)
UNKNOWN_FIELDS_ALLOWLIST_BY_KIND: dict[str, frozenset[str]] = {
    "original_sample": frozenset(),
    "upstream_pinned": frozenset(),
    "synthetic_fixture": frozenset(),
}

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

_SOURCE_KEYS = frozenset(
    (
        "source_id",
        "name",
        "license",
        "kind",
        "upstream_repo",
        "upstream_commit",
        "attribution",
        "notes",
    )
)

_PLACEABLE_KEYS = frozenset(
    (
        "id",
        "official_id",
        "names",
        "disambiguation",
        "category",
        "tags",
        "asset_key",
        "dimensions",
        "footprint_cells",
        "rotation",
        "paint_parts",
        "pattern_parts",
        "linking",
        "placement_support",
        "searchable",
        "collision_solid",
        "terrain_class",
        "building_dimensions",
        "verification",
        "recipe_ids",
        "acquisition_status",
        "provenance",
        "unknown_fields",
    )
)

_ITEM_KEYS = frozenset(
    (
        "id",
        "official_id",
        "names",
        "disambiguation",
        "category",
        "tags",
        "asset_key",
        "searchable",
        "recipe_ids",
        "acquisition_status",
        "provenance",
        "unknown_fields",
    )
)

_RECIPE_KEYS = frozenset(
    (
        "id",
        "method",
        "source_recipe_no",
        "output_item_id",
        "output_quantity",
        "ingredients",
        "provenance",
        "unknown_fields",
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


def _check_valid_utf8_str(value: str, path: str) -> None:
    try:
        value.encode("utf-8")
    except UnicodeEncodeError as exc:
        raise CatalogFormatError(f"Invalid lone Unicode surrogate at {path}", code="invalid_unicode") from exc


def _scan_redline_and_finite(obj: Any, path: str = "$", depth: int = 0) -> None:
    if depth > 64:
        raise CatalogFormatError("JSON nesting exceeds depth limit", code="json_depth")
    if isinstance(obj, float):
        if math.isnan(obj) or math.isinf(obj):
            raise CatalogFormatError(f"Non-finite number at {path} is forbidden", code="invalid_json")
    elif isinstance(obj, str):
        _check_valid_utf8_str(obj, path)
        if _FORBIDDEN_CONTENT_RE.search(obj):
            raise CatalogComplianceError(
                f"Redline compliance violation at {path}: URL or media file reference is forbidden",
                code="redline_url_media",
            )
    elif isinstance(obj, dict):
        for k, v in obj.items():
            if isinstance(k, str):
                _check_valid_utf8_str(k, f"{path}.<key>")
                if _FORBIDDEN_CONTENT_RE.search(k):
                    raise CatalogComplianceError(
                        f"Redline compliance violation at {path}: URL or media file reference in key is forbidden",
                        code="redline_url_media",
                    )
            _scan_redline_and_finite(v, f"{path}.{k}", depth + 1)
    elif isinstance(obj, list):
        for i, v in enumerate(obj):
            _scan_redline_and_finite(v, f"{path}[{i}]", depth + 1)


def _validate_exact_keys(obj: Mapping[str, Any], expected: frozenset[str], context: str) -> None:
    actual = set(obj.keys())
    if actual != expected:
        missing = sorted(expected - actual)
        extra = sorted(actual - expected)
        raise CatalogFormatError(
            f"Schema key mismatch in {context} (missing={missing}, extra={extra})",
            code="schema_key_mismatch",
        )


def _validate_optional_str(val: Any, field_name: str, context: str, *, non_empty: bool = False) -> None:
    if val is None:
        return
    if not isinstance(val, str):
        raise CatalogFormatError(f"{field_name} must be string or null in {context}", code="schema_key_mismatch")
    if non_empty and not val.strip():
        raise CatalogFormatError(f"{field_name} must be null or non-empty string in {context}", code="schema_key_mismatch")


def _validate_string_list_unique(val: Any, field_name: str, context: str, *, require_sorted: bool = False) -> list[str]:
    code = "recipe_index_mismatch" if field_name == "recipe_ids" else "schema_key_mismatch"
    if not isinstance(val, list):
        raise CatalogFormatError(f"{field_name} must be a list of strings in {context}", code=code)
    for elem in val:
        if not isinstance(elem, str) or not elem.strip():
            raise CatalogFormatError(f"{field_name} elements must be non-empty strings in {context}", code=code)
    if len(val) != len(set(val)):
        raise CatalogFormatError(f"{field_name} must not contain duplicate entries in {context}", code=code)
    if require_sorted and val != sorted(val):
        raise CatalogFormatError(f"{field_name} must be sorted in {context}", code=code)
    return val


def _validate_unknown_fields(
    uf: Any,
    source: Mapping[str, Any],
    context: str,
) -> None:
    if not isinstance(uf, dict):
        raise CatalogFormatError(f"unknown_fields must be an object in {context}", code="schema_key_mismatch")

    # Enforce static allowlist across ALL source kinds; never echo cell values
    if uf:
        source_kind = source["kind"]
        allowed_keys = UNKNOWN_FIELDS_ALLOWLIST_BY_KIND.get(source_kind, frozenset())
        disallowed = [k for k in uf.keys() if not isinstance(k, str) or k not in allowed_keys]
        if disallowed:
            raise CatalogComplianceError(
                f"Disallowed unknown_fields ({len(disallowed)} key(s)) for source kind "
                f"{source_kind!r} in {context}",
                code="unknown_field_forbidden",
            )

    for key, val in uf.items():
        if not isinstance(key, str) or not key:
            raise CatalogFormatError(f"Invalid unknown_fields key in {context}", code="unknown_field_value")
        if isinstance(val, list):
            for elem in val:
                if isinstance(elem, float) and (math.isnan(elem) or math.isinf(elem)):
                    raise CatalogFormatError(f"Non-finite number in unknown_fields.{key} ({context})", code="unknown_field_value")
                if not isinstance(elem, (str, int, float, bool, type(None))):
                    raise CatalogFormatError(f"Non-scalar list item in unknown_fields.{key} ({context})", code="unknown_field_value")
        else:
            if isinstance(val, float) and (math.isnan(val) or math.isinf(val)):
                raise CatalogFormatError(f"Non-finite number in unknown_fields.{key} ({context})", code="unknown_field_value")
            if not isinstance(val, (str, int, float, bool, type(None))):
                raise CatalogFormatError(f"Non-scalar value in unknown_fields.{key} ({context})", code="unknown_field_value")


def _validate_provenance(
    prov: Any, sources_by_id: Mapping[str, dict[str, Any]], context: str
) -> dict[str, Any]:
    if not isinstance(prov, dict):
        raise CatalogFormatError(f"provenance must be an object in {context}", code="schema_key_mismatch")
    if set(prov.keys()) != {"source_id", "source_record_id", "license"}:
        raise CatalogFormatError(f"Invalid provenance keys in {context}", code="schema_key_mismatch")
    sid = prov["source_id"]
    if not isinstance(sid, str) or sid not in sources_by_id:
        raise CatalogFormatError(f"Unregistered provenance.source_id {sid!r} in {context}", code="source_identity_mismatch")
    if not isinstance(prov["source_record_id"], str) or not prov["source_record_id"]:
        raise CatalogFormatError(f"Empty provenance.source_record_id in {context}", code="schema_key_mismatch")
    if prov["license"] != sources_by_id[sid]["license"]:
        raise CatalogComplianceError(
            f"Provenance license mismatch in {context}: "
            f"entry has {prov['license']!r}, source {sid!r} declares {sources_by_id[sid]['license']!r}",
            code="license_mismatch",
        )
    return sources_by_id[sid]


def _validate_names(names: Any, context: str) -> None:
    if not isinstance(names, dict) or set(names.keys()) != {"zh", "ja", "en"}:
        raise CatalogFormatError(f"Invalid names object in {context}", code="schema_key_mismatch")
    if not isinstance(names["zh"], str) or not names["zh"].strip():
        raise CatalogFormatError(f"names.zh must be a non-empty string in {context}", code="schema_key_mismatch")
    for lang in ("ja", "en"):
        val = names[lang]
        if val is not None and (not isinstance(val, str) or not val.strip()):
            raise CatalogFormatError(f"names.{lang} must be null or non-empty string in {context}", code="schema_key_mismatch")


def _validate_asset_key(asset_key: Any, context: str) -> None:
    if not isinstance(asset_key, str) or not ASSET_KEY_RE.match(asset_key):
        raise CatalogComplianceError(f"Invalid asset_key {asset_key!r} in {context}", code="asset_key_invalid")


def _validate_dimensions_obj(dims: Any, context: str) -> dict[str, int]:
    if not isinstance(dims, dict) or set(dims.keys()) != {"width", "height", "depth"}:
        raise CatalogFormatError(f"Invalid dimensions object in {context}", code="schema_key_mismatch")
    for axis in ("width", "height", "depth"):
        if not is_strict_positive_int(dims[axis]):
            raise CatalogFormatError(f"Invalid dimensions.{axis} in {context}: {dims[axis]!r}", code="schema_key_mismatch")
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
    state: dict[str, int] = {}
    path: list[str] = []

    for node in sorted(adj):
        if node in state:
            continue
        state[node] = 1
        path.append(node)
        stack = [iter(sorted(adj[node]))]
        while stack:
            nxt = next(stack[-1], None)
            if nxt is None:
                stack.pop()
                state[path.pop()] = 2
                continue
            st = state.get(nxt, 0)
            if st == 1:
                idx = path.index(nxt)
                cyc = path[idx:]
                min_pos = min(range(len(cyc)), key=lambda i: cyc[i])
                canon = tuple(cyc[min_pos:] + cyc[:min_pos])
                cycles.add(canon)
            elif st == 0:
                state[nxt] = 1
                path.append(nxt)
                stack.append(iter(sorted(adj.get(nxt, ()))))

    return [list(c) for c in sorted(cycles)]


def validate_catalog(catalog: Mapping[str, Any]) -> ValidationReport:
    """Validate structural integrity, schema alignment, geometry/permission invariants, and compliance redlines."""
    # Check keys too, before rejecting unexpected fields.
    _scan_redline_and_finite(catalog)
    if not isinstance(catalog, Mapping):
        raise CatalogFormatError("Catalog root must be a JSON object", code="schema_key_mismatch")

    _validate_exact_keys(catalog, _TOP_LEVEL_KEYS, "catalog root")

    if catalog["schema_version"] != SCHEMA_VERSION:
        raise CatalogFormatError(
            f"Unsupported schema_version: {catalog['schema_version']!r} (expected {SCHEMA_VERSION!r})",
            code="schema_key_mismatch",
        )
    if catalog["geometry_authority"] != GEOMETRY_AUTHORITY:
        raise CatalogFormatError(
            f"geometry_authority must be {GEOMETRY_AUTHORITY!r}, got {catalog['geometry_authority']!r}",
            code="schema_key_mismatch",
        )
    cs = catalog["coordinate_system"]
    if (
        not isinstance(cs, dict)
        or not isinstance(cs.get("rotations_deg"), list)
        or not all(isinstance(deg, int) and not isinstance(deg, bool) for deg in cs["rotations_deg"])
        or cs != COORDINATE_SYSTEM
    ):
        raise CatalogFormatError("coordinate_system does not match standard PokoLoom coordinate system", code="coordinate_system_mismatch")
    if not isinstance(catalog["catalog_id"], str) or not CATALOG_ID_RE.match(catalog["catalog_id"]):
        raise CatalogFormatError(
            f"Invalid catalog_id {catalog['catalog_id']!r} (must match {CATALOG_ID_RE.pattern})",
            code="schema_key_mismatch",
        )
    if not isinstance(catalog["catalog_version"], str) or not catalog["catalog_version"].strip():
        raise CatalogFormatError("catalog_version must be a non-empty string", code="schema_key_mismatch")

    # Sources
    sources = catalog["sources"]
    if not isinstance(sources, list) or not sources:
        raise CatalogFormatError("sources must be a non-empty list", code="source_identity_mismatch")
    sources_by_id: dict[str, dict[str, Any]] = {}
    for idx, src in enumerate(sources):
        sctx = f"sources[{idx}]"
        if not isinstance(src, dict):
            raise CatalogFormatError(f"{sctx} must be an object", code="schema_key_mismatch")
        _validate_exact_keys(src, _SOURCE_KEYS, sctx)
        sid = src["source_id"]
        if not isinstance(sid, str) or not CATALOG_ID_RE.match(sid):
            raise CatalogFormatError(f"Invalid {sctx}.source_id: {sid!r}", code="source_identity_mismatch")
        if sid in sources_by_id:
            raise CatalogFormatError(f"Duplicate source_id: {sid!r}", code="source_identity_mismatch")
        if not isinstance(src["name"], str) or not src["name"].strip():
            raise CatalogFormatError(f"Invalid {sctx}.name", code="source_identity_mismatch")
        if src["kind"] not in ALLOWED_SOURCE_KINDS:
            raise CatalogFormatError(f"Invalid {sctx}.kind: {src['kind']!r}", code="source_identity_mismatch")
        if not isinstance(src["license"], str) or not src["license"].strip():
            raise CatalogFormatError(f"Invalid {sctx}.license", code="source_identity_mismatch")
        for opt_field in ("upstream_repo", "upstream_commit", "attribution", "notes"):
            _validate_optional_str(src[opt_field], opt_field, sctx)
        validate_source_identity(src, sctx)
        sources_by_id[sid] = src

    placeables = catalog["placeables"]
    items = catalog["items"]
    recipes = catalog["recipes"]
    if not isinstance(placeables, list) or not isinstance(items, list) or not isinstance(recipes, list):
        raise CatalogFormatError("placeables, items, and recipes must be lists", code="schema_key_mismatch")

    all_entries: dict[str, dict[str, Any]] = {}
    seen_official_ids: set[str] = set()
    warnings: list[dict[str, Any]] = []
    zh_name_to_ids: dict[str, list[str]] = defaultdict(list)

    # Validate placeables
    for idx, p in enumerate(placeables):
        ctx = f"placeables[{idx}]"
        if not isinstance(p, dict):
            raise CatalogFormatError(f"{ctx} must be an object", code="schema_key_mismatch")
        _validate_exact_keys(p, _PLACEABLE_KEYS, ctx)

        pid = p["id"]
        oid = p["official_id"]
        if not isinstance(pid, str) or not pid:
            raise CatalogFormatError(f"{ctx}.id must be a non-empty string", code="schema_key_mismatch")
        if not isinstance(oid, str) or not oid:
            raise CatalogFormatError(f"{ctx}.official_id must be a non-empty string", code="schema_key_mismatch")
        if pid in all_entries:
            raise CatalogFormatError(f"Duplicate global id {pid!r}", code="cross_table_duplicate_id")
        if oid in seen_official_ids:
            raise CatalogFormatError(f"Duplicate global official_id {oid!r}", code="cross_table_duplicate_id")
        all_entries[pid] = p
        seen_official_ids.add(oid)

        pctx = f"{ctx}({pid})"
        _validate_names(p["names"], pctx)
        _validate_optional_str(p["disambiguation"], "disambiguation", pctx)
        _validate_optional_str(p["category"], "category", pctx)
        _validate_string_list_unique(p["tags"], "tags", pctx)
        _validate_asset_key(p["asset_key"], pctx)
        entry_source = _validate_provenance(p["provenance"], sources_by_id, pctx)
        _validate_unknown_fields(p["unknown_fields"], entry_source, pctx)

        dims = _validate_dimensions_obj(p["dimensions"], pctx)
        fp = p["footprint_cells"]
        if not is_strict_positive_int(fp) or fp != dims["width"] * dims["depth"]:
            raise CatalogFormatError(
                f"footprint_cells mismatch in {pctx}: footprint_cells does not equal width * depth",
                code="footprint_mismatch",
            )

        rot = p["rotation"]
        if not isinstance(rot, dict) or set(rot.keys()) != {"mode", "allowed_rotations", "bounds_by_deg"}:
            raise CatalogFormatError(f"Invalid rotation object in {pctx}", code="schema_key_mismatch")
        mode = rot["mode"]
        if mode not in ALLOWED_ROTATION_MODES:
            raise CatalogFormatError(f"Invalid rotation.mode {mode!r} in {pctx}", code="rotation_mode_mismatch")
        expected_rot = compute_rotation(dims, mode)

        # Strict type checks on allowed_rotations and bounds_by_deg (rejects bool == int trap)
        allowed_rot = rot["allowed_rotations"]
        if allowed_rot is not None:
            if not isinstance(allowed_rot, list) or not all(
                isinstance(a, int) and not isinstance(a, bool) for a in allowed_rot
            ):
                raise CatalogFormatError(f"Invalid rotation.allowed_rotations type in {pctx}", code="rotation_mode_mismatch")
        if allowed_rot != expected_rot["allowed_rotations"]:
            raise CatalogFormatError(
                f"rotation.allowed_rotations mismatch in {pctx}: "
                f"expected {expected_rot['allowed_rotations']!r}, got {allowed_rot!r}",
                code="rotation_mode_mismatch",
            )

        bounds = rot["bounds_by_deg"]
        if not isinstance(bounds, dict) or set(bounds.keys()) != {"0", "90", "180", "270"}:
            raise CatalogFormatError(f"Invalid rotation.bounds_by_deg keys in {pctx}", code="rotation_bounds_mismatch")
        for deg in ("0", "90", "180", "270"):
            _validate_dimensions_obj(bounds[deg], f"{pctx}.rotation.bounds_by_deg[{deg}]")
        if bounds != expected_rot["bounds_by_deg"]:
            raise CatalogFormatError(f"rotation.bounds_by_deg mismatch in {pctx}", code="rotation_bounds_mismatch")

        for part_field in ("paint_parts", "pattern_parts"):
            parts = p[part_field]
            if not isinstance(parts, list) or not all(is_strict_positive_int(x) for x in parts):
                raise CatalogFormatError(f"{part_field} must be a list of positive ints in {pctx}", code="schema_key_mismatch")
            if parts != sorted(set(parts)):
                raise CatalogFormatError(f"{part_field} must be sorted and unique in {pctx}", code="schema_key_mismatch")

        linking = p["linking"]
        if not isinstance(linking, dict) or set(linking.keys()) != {"adjustable"} or not isinstance(linking["adjustable"], bool):
            raise CatalogFormatError(f"Invalid linking object in {pctx}", code="schema_key_mismatch")

        ver = p["verification"]
        if not isinstance(ver, dict) or set(ver.keys()) != {"level", "notes"}:
            raise CatalogFormatError(f"Invalid verification object in {pctx}", code="schema_key_mismatch")
        ver_level = ver["level"]
        if ver_level not in ALLOWED_VERIFICATION_LEVELS:
            raise CatalogFormatError(f"Invalid verification.level {ver_level!r} in {pctx}", code="permission_matrix")
        _validate_optional_str(ver["notes"], "verification.notes", pctx)

        # Source-vs-verification integrity checks
        source_kind = entry_source["kind"]
        if source_kind == "original_sample" and ver_level == "hardware_l4":
            raise CatalogFormatError(
                f"Original sample entry {pctx} must not claim verification.level='hardware_l4' "
                f"(use 'sample_declared' or 'unverified')",
                code="permission_matrix",
            )
        if source_kind == "synthetic_fixture" and ver_level in ("hardware_l4", "sample_declared"):
            raise CatalogFormatError(
                f"Synthetic fixture entry {pctx} cannot claim verification.level={ver_level!r}",
                code="permission_matrix",
            )
        if source_kind == "upstream_pinned" and ver_level == "sample_declared":
            raise CatalogFormatError(
                f"Upstream entry {pctx} cannot claim verification.level='sample_declared'",
                code="permission_matrix",
            )

        # Fail-Closed placement_support + source-backed permission evidence closure
        ps = p["placement_support"]
        if not isinstance(ps, dict) or set(ps.keys()) != {"auto_build_supported", "install_type", "unsupported_reason"}:
            raise CatalogFormatError(f"Invalid placement_support in {pctx}", code="schema_key_mismatch")
        install_type = ps["install_type"]
        auto_build = ps["auto_build_supported"]
        reason = ps["unsupported_reason"]
        if install_type not in ALLOWED_INSTALL_TYPES or not isinstance(auto_build, bool):
            raise CatalogFormatError(f"Invalid placement_support values in {pctx}", code="permission_matrix")

        if auto_build:
            if install_type != "ground_standard":
                raise CatalogFormatError(
                    f"Fail-Closed violation in {pctx}: auto_build_supported=true requires "
                    f"install_type='ground_standard', got {install_type!r}",
                    code="permission_matrix",
                )
            if mode == "unknown" or not allowed_rot:
                raise CatalogFormatError(
                    f"Fail-Closed violation in {pctx}: auto_build_supported=true requires "
                    f"known rotation.mode and non-empty allowed_rotations",
                    code="permission_matrix",
                )
            if source_kind == "original_sample" and ver_level != "sample_declared":
                raise CatalogFormatError(
                    f"Fail-Closed violation in {pctx}: original_sample auto_build_supported=true "
                    f"requires verification.level='sample_declared', got {ver_level!r}",
                    code="permission_matrix",
                )
            if source_kind == "upstream_pinned" and ver_level != "hardware_l4":
                raise CatalogFormatError(
                    f"Fail-Closed violation in {pctx}: upstream_pinned auto_build_supported=true "
                    f"requires verification.level='hardware_l4', got {ver_level!r}",
                    code="permission_matrix",
                )
            if source_kind == "synthetic_fixture":
                raise CatalogFormatError(
                    f"Fail-Closed violation in {pctx}: synthetic_fixture cannot grant auto_build_supported=true",
                    code="permission_matrix",
                )
            if reason is not None:
                raise CatalogFormatError(
                    f"unsupported_reason must be null when auto_build_supported=true in {pctx}",
                    code="permission_matrix",
                )
        else:
            if not isinstance(reason, str) or not reason.strip():
                raise CatalogFormatError(
                    f"unsupported_reason must be a non-empty string when auto_build_supported=false in {pctx}",
                    code="permission_matrix",
                )

        if not isinstance(p["searchable"], bool):
            raise CatalogFormatError(f"searchable must be boolean in {pctx}", code="schema_key_mismatch")
        if p["collision_solid"] is not None and not isinstance(p["collision_solid"], bool):
            raise CatalogFormatError(f"collision_solid must be boolean or null in {pctx}", code="schema_key_mismatch")
        if p["terrain_class"] is not None and p["terrain_class"] not in ALLOWED_TERRAIN_CLASSES:
            raise CatalogFormatError(f"Invalid terrain_class in {pctx}", code="schema_key_mismatch")
        if p["building_dimensions"] is not None:
            _validate_dimensions_obj(p["building_dimensions"], f"{pctx}.building_dimensions")

        rids = _validate_string_list_unique(p["recipe_ids"], "recipe_ids", pctx, require_sorted=True)
        expected_acq = "craftable" if rids else "external_or_unmapped"
        if p["acquisition_status"] != expected_acq:
            raise CatalogFormatError(
                f"acquisition_status mismatch in {pctx}: expected {expected_acq!r}, got {p['acquisition_status']!r}",
                code="acquisition_recipe_mismatch",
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
            raise CatalogFormatError(f"{ctx} must be an object", code="schema_key_mismatch")
        _validate_exact_keys(item, _ITEM_KEYS, ctx)

        iid = item["id"]
        oid = item["official_id"]
        if not isinstance(iid, str) or not iid:
            raise CatalogFormatError(f"{ctx}.id must be a non-empty string", code="schema_key_mismatch")
        if not isinstance(oid, str) or not oid:
            raise CatalogFormatError(f"{ctx}.official_id must be a non-empty string", code="schema_key_mismatch")
        if iid in all_entries:
            raise CatalogFormatError(f"Duplicate global id {iid!r}", code="cross_table_duplicate_id")
        if oid in seen_official_ids:
            raise CatalogFormatError(f"Duplicate global official_id {oid!r}", code="cross_table_duplicate_id")
        all_entries[iid] = item
        seen_official_ids.add(oid)

        ictx = f"{ctx}({iid})"
        _validate_names(item["names"], ictx)
        _validate_optional_str(item["disambiguation"], "disambiguation", ictx)
        _validate_optional_str(item["category"], "category", ictx)
        _validate_string_list_unique(item["tags"], "tags", ictx)
        _validate_asset_key(item["asset_key"], ictx)
        entry_source = _validate_provenance(item["provenance"], sources_by_id, ictx)
        _validate_unknown_fields(item["unknown_fields"], entry_source, ictx)

        if not isinstance(item["searchable"], bool):
            raise CatalogFormatError(f"searchable must be boolean in {ictx}", code="schema_key_mismatch")
        rids = _validate_string_list_unique(item["recipe_ids"], "recipe_ids", ictx, require_sorted=True)
        acq = item["acquisition_status"]
        if rids:
            if acq != "craftable":
                raise CatalogFormatError(f"acquisition_status must be 'craftable' in {ictx}", code="acquisition_recipe_mismatch")
        else:
            if acq not in ("base_material", "external_or_unmapped"):
                raise CatalogFormatError(f"Invalid acquisition_status {acq!r} in {ictx}", code="acquisition_recipe_mismatch")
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
            raise CatalogFormatError(f"{ctx} must be an object", code="schema_key_mismatch")
        _validate_exact_keys(rec, _RECIPE_KEYS, ctx)

        rid = rec["id"]
        if not isinstance(rid, str) or not rid:
            raise CatalogFormatError(f"{ctx}.id must be a non-empty string", code="schema_key_mismatch")
        if rid in seen_recipe_ids:
            raise CatalogFormatError(f"Duplicate recipe id {rid!r}", code="recipe_index_mismatch")
        seen_recipe_ids.add(rid)

        rctx = f"{ctx}({rid})"
        if rec["method"] not in ALLOWED_RECIPE_METHODS:
            raise CatalogFormatError(f"Invalid recipe.method in {rctx}", code="schema_key_mismatch")
        _validate_optional_str(rec["source_recipe_no"], "source_recipe_no", rctx, non_empty=True)
        out_id = rec["output_item_id"]
        if not isinstance(out_id, str) or out_id not in all_entries:
            raise CatalogFormatError(f"Dangling recipe.output_item_id {out_id!r} in {rctx}", code="recipe_index_mismatch")
        if not is_strict_positive_int(rec["output_quantity"]):
            raise CatalogFormatError(f"Invalid output_quantity in {rctx}", code="schema_key_mismatch")

        entry_source = _validate_provenance(rec["provenance"], sources_by_id, rctx)
        _validate_unknown_fields(rec["unknown_fields"], entry_source, rctx)

        ings = rec["ingredients"]
        if not isinstance(ings, list) or not ings:
            raise CatalogFormatError(f"ingredients must be a non-empty list in {rctx}", code="schema_key_mismatch")
        seen_ing_items: set[str] = set()
        seen_ing_wildcards: set[str] = set()
        for ing_idx, ing in enumerate(ings):
            ing_ctx = f"{rctx}.ingredients[{ing_idx}]"
            if not isinstance(ing, dict) or set(ing.keys()) != {"kind", "item_id", "wildcard_code", "quantity"}:
                raise CatalogFormatError(f"Invalid ingredient object in {ing_ctx}", code="schema_key_mismatch")
            if not is_strict_positive_int(ing["quantity"]):
                raise CatalogFormatError(f"Invalid ingredient quantity in {ing_ctx}", code="schema_key_mismatch")
            kind = ing["kind"]
            if kind == "item":
                iid = ing["item_id"]
                if not isinstance(iid, str) or iid not in all_entries:
                    raise CatalogFormatError(f"Dangling ingredient item_id {iid!r} in {ing_ctx}", code="schema_key_mismatch")
                if ing["wildcard_code"] is not None:
                    raise CatalogFormatError(f"wildcard_code must be null for kind='item' in {ing_ctx}", code="schema_key_mismatch")
                if iid in seen_ing_items:
                    raise CatalogFormatError(f"Duplicate ingredient item_id {iid!r} in {rctx}", code="schema_key_mismatch")
                seen_ing_items.add(iid)
            elif kind == "wildcard_any_ingredient":
                if ing["item_id"] is not None or ing["wildcard_code"] != "0":
                    raise CatalogFormatError(
                        f"wildcard_any_ingredient requires item_id=null and wildcard_code='0' in {ing_ctx}",
                        code="schema_key_mismatch",
                    )
                if "0" in seen_ing_wildcards:
                    raise CatalogFormatError(f"Duplicate wildcard_code '0' in {rctx}", code="schema_key_mismatch")
                seen_ing_wildcards.add("0")
                warnings.append(
                    {"code": "WILDCARD_INGREDIENT", "recipe_id": rid, "wildcard_code": "0"}
                )
            else:
                raise CatalogFormatError(f"Invalid ingredient kind {kind!r} in {ing_ctx}", code="schema_key_mismatch")

        recipes_by_output[out_id].append(rid)

    # Bidirectional recipe_ids check
    for eid, entry in all_entries.items():
        expected_rids = sorted(recipes_by_output.get(eid, ()))
        if entry["recipe_ids"] != expected_rids:
            raise CatalogFormatError(
                f"Bidirectional recipe_ids mismatch for {eid!r}: "
                f"entry has {entry['recipe_ids']!r}, recipes reference {expected_rids!r}",
                code="recipe_index_mismatch",
            )

    # Duplicate zh names warning
    for zh_name in sorted(zh_name_to_ids):
        ids = sorted(zh_name_to_ids[zh_name])
        if len(ids) > 1:
            warnings.append({"code": "DUPLICATE_NAME", "name_zh": zh_name, "item_ids": ids})

    # Recipe cycle warning
    for cycle in _detect_recipe_cycles(recipes):
        warnings.append({"code": "RECIPE_CYCLE_DETECTED", "cycle": cycle})

    warnings.sort(
        key=lambda w: (
            w["code"],
            str(w.get("item_id") or w.get("recipe_id") or w.get("name_zh") or w.get("cycle")),
        )
    )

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
