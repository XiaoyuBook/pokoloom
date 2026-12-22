"""Deterministic canonical serializer, path-conflict guard, and atomic writer."""

from __future__ import annotations

import json
import os
from pathlib import Path
import secrets
import tempfile
from typing import Any, Mapping, Sequence

from .models import CatalogFormatError, CatalogIOError, format_safe_os_error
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
    """Serialize payload with sort_keys=True, 2-space indent, UTF-8, LF ending, allow_nan=False."""
    try:
        return json.dumps(payload, ensure_ascii=False, indent=2, sort_keys=True, allow_nan=False) + "\n"
    except ValueError as exc:
        raise CatalogFormatError(f"Non-standard JSON value cannot be serialized: {exc}") from exc


def check_path_conflicts(
    input_dir: Path,
    input_files: Sequence[Path],
    output_path: Path,
    report_path: Path | None = None,
) -> None:
    """Reject directory targets and any overlap between output/report paths and input directory/files."""
    resolved_input_dir = input_dir.resolve()
    resolved_inputs = {p.resolve() for p in input_files}
    resolved_output = output_path.resolve()

    if output_path.exists() and output_path.is_dir():
        raise CatalogIOError(f"Output path is an existing directory: {output_path.name}")
    if resolved_output == resolved_input_dir or resolved_output in resolved_inputs:
        raise CatalogIOError(f"Output path conflicts with input source: {output_path.name}")

    if report_path is not None:
        if report_path.exists() and report_path.is_dir():
            raise CatalogIOError(f"Report path is an existing directory: {report_path.name}")
        resolved_report = report_path.resolve()
        if resolved_report == resolved_output:
            raise CatalogIOError(
                f"Report path conflicts with output path: {report_path.name}"
            )
        if resolved_report == resolved_input_dir or resolved_report in resolved_inputs:
            raise CatalogIOError(f"Report path conflicts with input source: {report_path.name}")


def _stage_temp_file(target: Path, content: str) -> Path:
    """Stage UTF-8 LF content into a fsync'd temp file; cleans up on any write/fsync failure."""
    tmp_path: Path | None = None
    try:
        encoded = content.encode("utf-8")
    except UnicodeEncodeError as exc:
        raise CatalogFormatError(
            f"Unencodable UTF-8 content (lone surrogate) for {target.name}"
        ) from exc
    try:
        if target.exists() and target.is_dir():
            raise CatalogIOError(f"Target path is an existing directory: {target.name}")
        target.parent.mkdir(parents=True, exist_ok=True)
        mode = None
        if os.name == "posix" and target.is_file():
            mode = target.stat().st_mode & 0o777
        if os.name == "posix" and mode is None:
            # Exclusive creation applies the caller's umask without changing it process-wide.
            candidate = target.with_name(f".{target.name}.{secrets.token_hex(12)}.tmp")
            staged = candidate.open("xb")
        else:
            staged = tempfile.NamedTemporaryFile(
                mode="wb", dir=target.parent, prefix=f".{target.name}.", suffix=".tmp", delete=False,
            )
        with staged as tmp_file:
            tmp_path = Path(tmp_file.name)
            tmp_file.write(encoded)
            tmp_file.flush()
            if mode is not None:
                os.fchmod(tmp_file.fileno(), mode)
            os.fsync(tmp_file.fileno())
        ready_path = tmp_path
        tmp_path = None
        return ready_path
    except CatalogIOError:
        raise
    except OSError as exc:
        raise CatalogIOError(
            f"Failed to stage output file {target.name}: {format_safe_os_error(exc)}"
        ) from exc
    finally:
        _cleanup_temp(tmp_path)


def _cleanup_temp(path: Path | None) -> None:
    if path is not None and path.exists():
        try:
            path.unlink()
        except OSError:
            pass


def atomic_write_text(target: Path, content: str) -> None:
    """Write UTF-8 LF text via same-directory temp file + fsync + os.replace."""
    tmp_path: Path | None = None
    try:
        tmp_path = _stage_temp_file(target, content)
        os.replace(tmp_path, target)
        tmp_path = None
    except (CatalogIOError, CatalogFormatError):
        raise
    except OSError as exc:
        raise CatalogIOError(
            f"Failed to commit output file {target.name}: {format_safe_os_error(exc)}"
        ) from exc
    finally:
        _cleanup_temp(tmp_path)


def atomic_write_outputs(
    primary_target: Path,
    primary_content: str,
    report_target: Path | None = None,
    report_content: str | None = None,
) -> None:
    """Stage all temp files first, commit secondary report BEFORE main catalog, clean up on failure."""
    tmp_primary: Path | None = None
    tmp_report: Path | None = None
    active_target_name = primary_target.name
    try:
        if report_target is not None and report_content is not None:
            tmp_report = _stage_temp_file(report_target, report_content)
        tmp_primary = _stage_temp_file(primary_target, primary_content)

        # Commit report FIRST so any report failure leaves existing primary catalog untouched
        if report_target is not None and tmp_report is not None:
            active_target_name = report_target.name
            os.replace(tmp_report, report_target)
            tmp_report = None

        active_target_name = primary_target.name
        os.replace(tmp_primary, primary_target)
        tmp_primary = None
    except (CatalogIOError, CatalogFormatError):
        raise
    except OSError as exc:
        raise CatalogIOError(
            f"Failed to commit output file {active_target_name}: {format_safe_os_error(exc)}"
        ) from exc
    finally:
        _cleanup_temp(tmp_report)
        _cleanup_temp(tmp_primary)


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

    Stage 1: Path conflict & target-type pre-check
    Stage 2: Source loading, pinned integrity & header/row validation
    Stage 3: Canonicalization & full catalog/compliance validation
    Stage 4: Stage both temp files, commit report first, commit main catalog last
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
    atomic_write_outputs(output_path, serialized_catalog, report_path, serialized_report)

    return catalog, val_report, full_report
