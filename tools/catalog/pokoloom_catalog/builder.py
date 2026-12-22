"""Deterministic canonical serializer, path-conflict guard, and atomic writer."""

from __future__ import annotations

import json
import os
from pathlib import Path
import tempfile
from typing import Any, Mapping, Sequence

from .models import CatalogIOError
from .sources import SourceAdapter
from .validator import ValidationReport, validate_catalog


def canonicalize_catalog(catalog: Mapping[str, Any]) -> dict[str, Any]:
    """Return a canonically sorted deep structure ready for deterministic serialization."""
    out = dict(catalog)
    out["sources"] = sorted(catalog["sources"], key=lambda s: s["source_id"])
    out["placeables"] = sorted(catalog["placeables"], key=lambda p: p["id"])
    out["items"] = sorted(catalog["items"], key=lambda i: i["id"])
    out["recipes"] = sorted(catalog["recipes"], key=lambda r: r["id"])
    return out


def serialize_deterministic_json(payload: Mapping[str, Any]) -> str:
    """Serialize payload with sort_keys=True, 2-space indent, UTF-8, LF ending."""
    return json.dumps(payload, ensure_ascii=False, indent=2, sort_keys=True) + "\n"


def check_path_conflicts(
    input_dir: Path,
    input_files: Sequence[Path],
    output_path: Path,
    report_path: Path | None = None,
) -> None:
    """Reject any overlap between output/report paths and input directory/files."""
    resolved_input_dir = input_dir.resolve()
    resolved_inputs = {p.resolve() for p in input_files}
    resolved_output = output_path.resolve()

    if resolved_output == resolved_input_dir or resolved_output in resolved_inputs:
        raise CatalogIOError(f"Output path conflicts with input source: {output_path}")

    if report_path is not None:
        resolved_report = report_path.resolve()
        if resolved_report == resolved_output:
            raise CatalogIOError(
                f"Report path conflicts with output path: {report_path} == {output_path}"
            )
        if resolved_report == resolved_input_dir or resolved_report in resolved_inputs:
            raise CatalogIOError(f"Report path conflicts with input source: {report_path}")


def atomic_write_text(target: Path, content: str) -> None:
    """Write UTF-8 LF text via same-directory temp file + fsync + os.replace."""
    target.parent.mkdir(parents=True, exist_ok=True)
    tmp_path: Path | None = None
    try:
        with tempfile.NamedTemporaryFile(
            mode="wb",
            dir=str(target.parent),
            prefix=f".{target.name}.",
            suffix=".tmp",
            delete=False,
        ) as tmp_file:
            tmp_path = Path(tmp_file.name)
            tmp_file.write(content.encode("utf-8"))
            tmp_file.flush()
            os.fsync(tmp_file.fileno())
        os.replace(tmp_path, target)
        tmp_path = None
    finally:
        if tmp_path is not None and tmp_path.exists():
            try:
                tmp_path.unlink()
            except OSError:
                pass


def build_catalog(
    adapter: SourceAdapter,
    input_dir: Path,
    output_path: Path,
    *,
    report_path: Path | None = None,
    catalog_id: str | None = None,
    catalog_version: str | None = None,
) -> tuple[dict[str, Any], ValidationReport, dict[str, Any]]:
    """Four-stage build pipeline with strict no-overwrite guarantee on any failure.

    Stage 1: Path conflict pre-check
    Stage 2: Source loading, pinned integrity & header/row validation
    Stage 3: Canonicalization & full catalog/compliance validation
    Stage 4: Atomic fsync + os.replace write
    """
    # Stage 1
    check_path_conflicts(input_dir, adapter.input_files(input_dir), output_path, report_path)

    # Stage 2
    raw_catalog, adapter_meta = adapter.load(
        input_dir, catalog_id=catalog_id, catalog_version=catalog_version
    )

    # Stage 3
    catalog = canonicalize_catalog(raw_catalog)
    val_report = validate_catalog(catalog)
    serialized_catalog = serialize_deterministic_json(catalog)

    full_report = val_report.to_dict()
    full_report["adapter"] = adapter_meta
    serialized_report = serialize_deterministic_json(full_report) if report_path is not None else None

    # Stage 4
    atomic_write_text(output_path, serialized_catalog)
    if report_path is not None and serialized_report is not None:
        atomic_write_text(report_path, serialized_report)

    return catalog, val_report, full_report
