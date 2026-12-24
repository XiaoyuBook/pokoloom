#!/usr/bin/env python3
"""CLI entrypoint for PokoLoom offline Pokopia material catalog tool."""

from __future__ import annotations

import argparse
import json
from pathlib import Path
import sys
from typing import Sequence

# Allow running directly via `python tools/catalog/cli.py`
_THIS_DIR = Path(__file__).resolve().parent
if str(_THIS_DIR) not in sys.path:
    sys.path.insert(0, str(_THIS_DIR))

from pokoloom_catalog.builder import (  # noqa: E402
    atomic_write_text,
    build_catalog,
    serialize_deterministic_json,
)
from pokoloom_catalog.models import (  # noqa: E402
    CatalogError,
    CatalogFormatError,
    CatalogIOError,
    expand_bom,
    parse_ascii_positive_int,
)
from pokoloom_catalog.sources import (  # noqa: E402
    LocalCsvSourceAdapter,
    XzonnTsvSourceAdapter,
    load_json_strict,
)
from pokoloom_catalog.validator import validate_catalog  # noqa: E402


def _print_warnings_stderr(report_dict: dict) -> None:
    counts = report_dict.get("warning_counts", {})
    if counts:
        summary = ", ".join(f"{k}={v}" for k, v in counts.items())
        print(f"[warnings] {summary}", file=sys.stderr)


def _cmd_build(args: argparse.Namespace) -> int:
    if args.adapter == "local_csv":
        adapter = LocalCsvSourceAdapter()
    elif args.adapter == "xzonn_tsv":
        adapter = XzonnTsvSourceAdapter(mode=args.xzonn_mode)
    else:
        raise CatalogFormatError(f"Unsupported adapter: {args.adapter!r}")

    _, _, full_report = build_catalog(
        adapter,
        Path(args.input),
        Path(args.output),
        report_path=Path(args.report) if args.report else None,
        catalog_id=args.catalog_id,
        catalog_version=args.catalog_version,
    )
    _print_warnings_stderr(full_report)
    summary = full_report["summary"]
    print(
        f"Built catalog: placeables={summary['placeables']}, "
        f"items={summary['items']}, recipes={summary['recipes']}"
    )
    return 0


def _cmd_validate(args: argparse.Namespace) -> int:
    input_path = Path(args.input)
    report_path = Path(args.report) if args.report else None
    if report_path is not None:
        if report_path.exists() and report_path.is_dir():
            raise CatalogIOError(f"Report path is an existing directory: {report_path.name}")
        if report_path.resolve() == input_path.resolve():
            raise CatalogIOError("Report path conflicts with input catalog path")

    catalog = load_json_strict(input_path)
    val_report = validate_catalog(catalog)
    report_dict = val_report.to_dict()
    if report_path is not None:
        atomic_write_text(report_path, serialize_deterministic_json(report_dict))
    _print_warnings_stderr(report_dict)
    summary = report_dict["summary"]
    print(
        f"Catalog valid: placeables={summary['placeables']}, "
        f"items={summary['items']}, recipes={summary['recipes']}"
    )
    return 0


def _parse_kv_pairs(pairs: Sequence[str], *, value_is_int: bool) -> dict:
    result: dict = {}
    for pair in pairs:
        if "=" not in pair:
            raise CatalogFormatError(f"Expected KEY=VALUE format, got {pair!r}")
        key, val = pair.split("=", 1)
        key = key.strip()
        val = val.strip()
        if not key or not val:
            raise CatalogFormatError(f"Empty key or value in {pair!r}")
        if value_is_int:
            qty = parse_ascii_positive_int(val, "quantity", f"argument {pair!r}")
            result[key] = result.get(key, 0) + qty
        else:
            if key in result:
                raise CatalogFormatError(f"Duplicate --override for item {key!r}")
            result[key] = val
    return result


def _cmd_bom(args: argparse.Namespace) -> int:
    catalog = load_json_strict(Path(args.input))
    validate_catalog(catalog)
    demands = _parse_kv_pairs(args.demand, value_is_int=True)
    overrides = _parse_kv_pairs(args.override or [], value_is_int=False)
    priorities = args.method_priority or ["craft,print_3d,cook"]
    if len(priorities) != 1:
        raise CatalogFormatError("Specify --method-priority only once as a comma-separated list")
    method_priority = tuple(m.strip() for m in priorities[0].split(","))
    result = expand_bom(
        catalog,
        demands,
        method_priority=method_priority,
        recipe_overrides=overrides,
    )
    print(serialize_deterministic_json(result), end="")
    return 0


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="pokoloom-catalog",
        description="Offline Pokopia material catalog builder, validator, and BOM tool.",
    )
    sub = parser.add_subparsers(dest="command", required=True)

    p_build = sub.add_parser("build", help="Convert a source directory into canonical catalog.json")
    p_build.add_argument("--adapter", choices=("local_csv", "xzonn_tsv"), required=True)
    p_build.add_argument("--input", required=True, help="Input source directory")
    p_build.add_argument("--output", required=True, help="Output catalog.json path")
    p_build.add_argument("--report", help="Optional validation/warning report JSON path")
    p_build.add_argument(
        "--xzonn-mode",
        choices=("pinned", "fixture"),
        default="pinned",
        help="Xzonn adapter mode (default: pinned)",
    )
    p_build.add_argument("--catalog-id", help="Optional catalog_id override")
    p_build.add_argument("--catalog-version", help="Optional catalog_version override")
    p_build.set_defaults(func=_cmd_build)

    p_val = sub.add_parser("validate", help="Validate an existing catalog.json file")
    p_val.add_argument("--input", required=True, help="Path to catalog.json")
    p_val.add_argument("--report", help="Optional validation/warning report JSON path")
    p_val.set_defaults(func=_cmd_validate)

    p_bom = sub.add_parser("bom", help="Expand deterministic batch BOM for requested items")
    p_bom.add_argument("--input", required=True, help="Path to catalog.json")
    p_bom.add_argument(
        "--demand",
        action="append",
        required=True,
        help="Target item demand in ITEM_ID=QTY format (repeatable)",
    )
    p_bom.add_argument(
        "--method-priority",
        action="append",
        help="Comma-separated recipe method priority (default: craft,print_3d,cook)",
    )
    p_bom.add_argument(
        "--override",
        action="append",
        help="Require ITEM_ID=RECIPE_ID (repeatable for different items; no fallback)",
    )
    p_bom.set_defaults(func=_cmd_bom)

    return parser


def main(argv: Sequence[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    try:
        return args.func(args)
    except CatalogError as exc:
        print(f"[error] {exc}", file=sys.stderr)
        return exc.exit_code


if __name__ == "__main__":
    raise SystemExit(main())
