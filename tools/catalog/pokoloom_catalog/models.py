"""Core data contracts, geometry calculations, and pure-integer BOM expansion."""

from __future__ import annotations

from collections import defaultdict, deque
import re
from typing import Any, Mapping, Sequence

SCHEMA_VERSION = "1.0.0"
GEOMETRY_AUTHORITY = "catalog"
COORDINATE_SYSTEM: dict[str, Any] = {
    "axes": ["width_x", "height_y", "depth_z"],
    "units": "grid_cell",
    "rotations_deg": [0, 90, 180, 270],
    "rotation_axis": "y_cw",
}

ALLOWED_ROTATION_MODES = ("unknown", "none", "2_way", "4_way")
ALLOWED_INSTALL_TYPES = (
    "unknown",
    "ground_standard",
    "wall_mount",
    "ceiling_mount",
    "water_surface",
    "multi_part_set",
    "special_other",
)
ALLOWED_RECIPE_METHODS = ("craft", "cook", "print_3d")
ALLOWED_SOURCE_KINDS = ("original_sample", "upstream_pinned", "synthetic_fixture")
ALLOWED_VERIFICATION_LEVELS = (
    "unverified",
    "sample_declared",
    "upstream_static",
    "hardware_l4",
)
ALLOWED_TERRAIN_CLASSES = ("natural_terrain", "building_block", "liquid")

CATALOG_ID_RE = re.compile(r"^[a-z0-9][a-z0-9._-]*$")
ASSET_KEY_RE = re.compile(r"^[a-z0-9_]+:[a-z0-9_/-]+$")
PINNED_XZONN_REPO = "Xzonn/PokemonPokopiaDatabase"
PINNED_XZONN_COMMIT = "63e362cb"
PINNED_XZONN_LICENSE = "GPL-3.0-only"
RESERVED_UPSTREAM_SOURCE_IDS = frozenset(("xzonn_pokopia_db",))
_DIMENSIONS_RE = re.compile(r"^\s*([1-9][0-9]*)\s*[×xX]\s*([1-9][0-9]*)\s*[×xX]\s*([1-9][0-9]*)\s*$")


class CatalogError(Exception):
    """Base error with deterministic CLI exit code."""

    exit_code: int = 2

    def __init__(self, message: str, exit_code: int | None = None, code: str | None = None) -> None:
        super().__init__(message)
        self.code = code
        if exit_code is not None:
            self.exit_code = exit_code


class CatalogIOError(CatalogError):
    """Missing input files, unreadable paths, or path overlap conflicts."""

    exit_code: int = 1


class CatalogFormatError(CatalogError):
    """Integrity, header, row structure, format, reference, or rule errors."""

    exit_code: int = 2


class CatalogComplianceError(CatalogError):
    """Redline compliance violations (URLs, media assets, excluded fields, license mismatch)."""

    exit_code: int = 3


def is_strict_positive_int(value: Any) -> bool:
    return isinstance(value, int) and not isinstance(value, bool) and value >= 1


def format_safe_os_error(exc: OSError) -> str:
    """Format OSError using only exception type and errno (never filename/filename2 paths)."""
    if exc.errno is not None:
        return f"{type(exc).__name__}(errno={exc.errno})"
    return type(exc).__name__


def parse_ascii_positive_int(raw: str, field_name: str, context: str) -> int:
    """Strictly parse ASCII base-10 positive integer (rejects Unicode superscripts and overlong ints)."""
    val = raw.strip()
    if not (val and val.isascii() and val.isdigit()):
        raise CatalogFormatError(f"Invalid positive integer {field_name}={raw[:32]!r} in {context}")
    try:
        num = int(val)
    except ValueError as exc:
        raise CatalogFormatError(
            f"Unrepresentable integer {field_name} (exceeds digit limit) in {context}"
        ) from exc
    if num < 1:
        raise CatalogFormatError(f"Invalid positive integer {field_name}={raw[:32]!r} in {context}")
    return num


def validate_source_identity(src: Mapping[str, Any], context: str) -> None:
    """Enforce consistent source identity rules across both ingestion and standalone validation."""
    kind = src.get("kind")
    source_id = src.get("source_id")
    upstream_repo = src.get("upstream_repo")
    upstream_commit = src.get("upstream_commit")
    license_str = src.get("license")

    if kind in ("original_sample", "synthetic_fixture"):
        if source_id in RESERVED_UPSTREAM_SOURCE_IDS:
            raise CatalogFormatError(
                f"Reserved upstream source_id {source_id!r} cannot be used with kind={kind!r} in {context}",
                code="source_identity_mismatch",
            )
        if upstream_repo == PINNED_XZONN_REPO:
            raise CatalogFormatError(
                f"Reserved upstream_repo {PINNED_XZONN_REPO!r} cannot be used with kind={kind!r} in {context}",
                code="source_identity_mismatch",
            )
    elif kind == "upstream_pinned":
        if not isinstance(upstream_repo, str) or not upstream_repo.strip():
            raise CatalogFormatError(
                f"upstream_pinned source requires non-empty upstream_repo in {context}",
                code="source_identity_mismatch",
            )
        if not isinstance(upstream_commit, str) or not upstream_commit.strip():
            raise CatalogFormatError(
                f"upstream_pinned source requires non-empty upstream_commit in {context}",
                code="source_identity_mismatch",
            )
        is_xzonn = source_id == "xzonn_pokopia_db" or upstream_repo == PINNED_XZONN_REPO
        if is_xzonn:
            if source_id != "xzonn_pokopia_db":
                raise CatalogFormatError(
                    f"upstream_repo {PINNED_XZONN_REPO!r} requires source_id='xzonn_pokopia_db' in {context}",
                    code="source_identity_mismatch",
                )
            if upstream_repo != PINNED_XZONN_REPO:
                raise CatalogFormatError(
                    f"source_id 'xzonn_pokopia_db' requires upstream_repo={PINNED_XZONN_REPO!r} in {context}",
                    code="source_identity_mismatch",
                )
            if upstream_commit != PINNED_XZONN_COMMIT:
                raise CatalogFormatError(
                    f"Unsupported Xzonn upstream_commit {upstream_commit!r} in {context} "
                    f"(expected pinned commit {PINNED_XZONN_COMMIT!r})",
                    code="source_identity_mismatch",
                )
            if license_str != PINNED_XZONN_LICENSE:
                raise CatalogComplianceError(
                    f"Xzonn pinned source license mismatch in {context}: "
                    f"expected {PINNED_XZONN_LICENSE!r}, got {license_str!r}",
                    code="license_mismatch",
                )


def parse_dimensions(text: str) -> dict[str, int]:
    """Parse 'W×H×D' or 'WxHxD' into positive integer dimensions."""
    if not isinstance(text, str):
        raise CatalogFormatError(f"Invalid dimensions value (expected string): {text!r}")
    match = _DIMENSIONS_RE.match(text)
    if not match:
        raise CatalogFormatError(f"Invalid dimensions format: {text[:64]!r}")
    try:
        width, height, depth = (int(match.group(1)), int(match.group(2)), int(match.group(3)))
    except ValueError as exc:
        raise CatalogFormatError("Dimensions axis exceeds integer digit limit") from exc
    return {"width": width, "height": height, "depth": depth}


def compute_rotation(dimensions: Mapping[str, int], mode: str) -> dict[str, Any]:
    """Compute theoretical 4-way bounds table and explicit allowed_rotations.

    Note: bounds_by_deg is strictly a theoretical geometric bounding-box calculation
    and does NOT imply that the game allows rotating or auto-building the item.
    """
    if mode not in ALLOWED_ROTATION_MODES:
        raise CatalogFormatError(f"Invalid rotation mode: {mode!r}")
    w = dimensions["width"]
    h = dimensions["height"]
    d = dimensions["depth"]
    if not (is_strict_positive_int(w) and is_strict_positive_int(h) and is_strict_positive_int(d)):
        raise CatalogFormatError(f"Dimensions must be positive integers: {dimensions!r}")

    if mode == "none":
        bounds = {
            "0": {"width": w, "height": h, "depth": d},
            "90": {"width": w, "height": h, "depth": d},
            "180": {"width": w, "height": h, "depth": d},
            "270": {"width": w, "height": h, "depth": d},
        }
        allowed: list[int] | None = [0]
    else:
        bounds = {
            "0": {"width": w, "height": h, "depth": d},
            "90": {"width": d, "height": h, "depth": w},
            "180": {"width": w, "height": h, "depth": d},
            "270": {"width": d, "height": h, "depth": w},
        }
        if mode == "unknown":
            allowed = None
        elif mode == "2_way":
            allowed = [0, 90]
        else:
            allowed = [0, 90, 180, 270]

    return {
        "mode": mode,
        "allowed_rotations": allowed,
        "bounds_by_deg": bounds,
    }


def ceil_div_batches(total_needed: int, output_quantity: int) -> tuple[int, int]:
    """Pure integer ceiling division returning (batches, surplus).

    Avoids float precision loss on arbitrarily large integers.
    """
    if not is_strict_positive_int(total_needed):
        raise CatalogFormatError(f"total_needed must be a positive integer: {total_needed!r}")
    if not is_strict_positive_int(output_quantity):
        raise CatalogFormatError(f"output_quantity must be a positive integer: {output_quantity!r}")
    batches = (total_needed + output_quantity - 1) // output_quantity
    surplus = batches * output_quantity - total_needed
    return batches, surplus


def expand_bom(
    catalog: Mapping[str, Any],
    demands: Mapping[str, int],
    method_priority: Sequence[str] = ("craft", "print_3d", "cook"),
    recipe_overrides: Mapping[str, str] | None = None,
) -> dict[str, Any]:
    """Deterministic multi-recipe BOM expansion with path cycle detection and integer batching."""
    if not method_priority:
        raise CatalogFormatError("--method-priority must not be empty")
    priority_index: dict[str, int] = {}
    for method in method_priority:
        if method not in ALLOWED_RECIPE_METHODS or method in priority_index:
            raise CatalogFormatError(
                f"Invalid or repeated --method-priority entry {method!r}; choose from {ALLOWED_RECIPE_METHODS}"
            )
        priority_index[method] = len(priority_index)

    entries_by_id: dict[str, dict[str, Any]] = {}
    for entry in catalog.get("placeables", ()):
        entries_by_id[entry["id"]] = entry
    for entry in catalog.get("items", ()):
        entries_by_id[entry["id"]] = entry

    recipes_by_output: dict[str, list[dict[str, Any]]] = defaultdict(list)
    recipes_by_id: dict[str, dict[str, Any]] = {}
    for recipe in catalog.get("recipes", ()):
        recipes_by_id[recipe["id"]] = recipe
        recipes_by_output[recipe["output_item_id"]].append(recipe)

    overrides = recipe_overrides or {}
    for item_id, recipe_id in overrides.items():
        if item_id not in entries_by_id:
            raise CatalogFormatError(f"Unknown --override item {item_id!r}")
        recipe = recipes_by_id.get(recipe_id)
        if recipe is None or recipe["output_item_id"] != item_id:
            raise CatalogFormatError(f"Invalid --override recipe {recipe_id!r} for item {item_id!r}")
        recipes_by_output[item_id] = [recipe]
    for candidates in recipes_by_output.values():
        candidates.sort(key=lambda r: (priority_index.get(r["method"], len(priority_index)), r["id"]))

    for item_id, qty in demands.items():
        if not is_strict_positive_int(qty):
            raise CatalogFormatError(f"Demand quantity for {item_id!r} must be >= 1, got {qty!r}")

    selected_recipes: dict[str, dict[str, Any]] = {}
    cyclic_items: set[str] = set()
    unresolved_items: set[str] = set()

    # Check if adding edge (src -> dst) would create a cycle in already selected_recipes
    def creates_graph_cycle(start_item: str, target_item: str) -> bool:
        stack = [target_item]
        seen: set[str] = set()
        while stack:
            cur = stack.pop()
            if cur == start_item:
                return True
            if cur in seen:
                continue
            seen.add(cur)
            rec = selected_recipes.get(cur)
            if rec is not None:
                for ing in rec["ingredients"]:
                    if ing["kind"] == "item" and ing["item_id"] is not None:
                        stack.append(ing["item_id"])
        return False

    def resolve_item(item_id: str, visiting: set[str]) -> bool:
        """Select an acyclic recipe (if craftable) for item_id along the current DFS path.

        Returns False only if item_id cannot be expanded without hitting a cycle on this path.
        """
        if item_id not in entries_by_id:
            unresolved_items.add(item_id)
            return True

        if item_id in selected_recipes:
            return True

        candidates = recipes_by_output.get(item_id)
        if not candidates:
            return True

        visiting.add(item_id)
        try:
            for candidate in candidates:
                ing_item_ids = [
                    ing["item_id"]
                    for ing in candidate["ingredients"]
                    if ing["kind"] == "item" and ing["item_id"] is not None
                ]
                # Direct/indirect cycle on current path or against already-selected subgraph
                if any(
                    iid in visiting or creates_graph_cycle(item_id, iid)
                    for iid in ing_item_ids
                ):
                    continue

                # Tentatively check all ingredient subtrees can resolve without cycle
                snapshot = dict(selected_recipes)
                ok = True
                for iid in ing_item_ids:
                    if not resolve_item(iid, visiting):
                        ok = False
                        break
                if ok and not any(creates_graph_cycle(item_id, iid) for iid in ing_item_ids):
                    selected_recipes[item_id] = candidate
                    return True
                # Roll back tentative selections from failed branch
                selected_recipes.clear()
                selected_recipes.update(snapshot)

            # An unforced ancestor can still backtrack to an acyclic branch.
            if item_id in overrides:
                blocked_overrides.add(overrides[item_id])
            return False
        finally:
            visiting.remove(item_id)

    for item_id in sorted(demands):
        if item_id not in entries_by_id:
            unresolved_items.add(item_id)
            continue
        blocked_overrides: set[str] = set()
        try:
            resolved = resolve_item(item_id, set())
        except RecursionError as exc:
            raise CatalogFormatError("BOM recipe chain exceeds depth limit") from exc
        if not resolved:
            if blocked_overrides:
                raise CatalogFormatError(
                    f"Recipe cycle expanding {item_id!r} with --override: {sorted(blocked_overrides)}"
                )
            cyclic_items.add(item_id)

    # Topological aggregation on the selected acyclic subgraph
    reachable: set[str] = set()
    stack = [iid for iid in sorted(demands) if iid in entries_by_id]
    while stack:
        cur = stack.pop()
        if cur in reachable:
            continue
        reachable.add(cur)
        rec = selected_recipes.get(cur)
        if rec is not None:
            for ing in rec["ingredients"]:
                if ing["kind"] == "item" and ing["item_id"] is not None:
                    stack.append(ing["item_id"])

    in_degree: dict[str, int] = {node: 0 for node in reachable}
    adj: dict[str, list[str]] = defaultdict(list)
    for node in reachable:
        rec = selected_recipes.get(node)
        if rec is not None:
            for ing in rec["ingredients"]:
                if ing["kind"] == "item" and ing["item_id"] is not None:
                    adj[node].append(ing["item_id"])
                    in_degree[ing["item_id"]] = in_degree.get(ing["item_id"], 0) + 1

    queue = deque(sorted(n for n, deg in in_degree.items() if deg == 0))
    topo_order: list[str] = []
    while queue:
        node = queue.popleft()
        topo_order.append(node)
        for nxt in sorted(adj.get(node, ())):
            in_degree[nxt] -= 1
            if in_degree[nxt] == 0:
                queue.append(nxt)

    needed: dict[str, int] = defaultdict(int)
    for item_id, qty in demands.items():
        if item_id in entries_by_id:
            needed[item_id] += qty

    base_materials: dict[str, int] = defaultdict(int)
    external_or_unmapped: dict[str, int] = defaultdict(int)
    wildcard_materials: dict[str, int] = defaultdict(int)
    surplus_map: dict[str, int] = {}

    for node in topo_order:
        total_req = needed.get(node, 0)
        if total_req <= 0:
            continue
        rec = selected_recipes.get(node)
        if rec is None:
            if node not in cyclic_items:
                entry = entries_by_id[node]
                if entry.get("acquisition_status") == "external_or_unmapped":
                    external_or_unmapped[node] += total_req
                else:
                    base_materials[node] += total_req
            continue

        batches, surplus = ceil_div_batches(total_req, rec["output_quantity"])
        if surplus > 0:
            surplus_map[node] = surplus
        for ing in rec["ingredients"]:
            ing_qty = batches * ing["quantity"]
            if ing["kind"] == "wildcard_any_ingredient":
                code = str(ing["wildcard_code"])
                wildcard_materials[code] += ing_qty
            else:
                needed[str(ing["item_id"])] += ing_qty

    return {
        "base_materials": {k: base_materials[k] for k in sorted(base_materials)},
        "external_or_unmapped": {
            k: external_or_unmapped[k] for k in sorted(external_or_unmapped)
        },
        "wildcard_materials": {k: wildcard_materials[k] for k in sorted(wildcard_materials)},
        "unresolved_items": sorted(unresolved_items),
        "cyclic_items": sorted(cyclic_items),
        "surplus": {k: surplus_map[k] for k in sorted(surplus_map)},
        "selected_recipes": {k: selected_recipes[k]["id"] for k in sorted(selected_recipes)},
    }
