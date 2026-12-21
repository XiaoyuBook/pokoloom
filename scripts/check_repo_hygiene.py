#!/usr/bin/env python3
"""Minimal repository license & copyright hygiene gate for PokoLoom.

Enforces the #3 compliance boundary on tracked files:
1. Standard GNU GPL v3.0 LICENSE exists at repository root.
2. No unauthorized image, texture, 3D model, or game-package files are tracked.
3. No direct HTTP(S) asset download URLs (images/textures/3D models) appear in
   tracked text files.
4. Tracked text files are valid UTF-8 without BOM.
"""

from __future__ import annotations

import pathlib
import posixpath
import re
import subprocess
import sys
from collections.abc import Iterable

# Extensions prohibited everywhere (including any future original-asset folder).
HARD_BLOCKED_EXTENSIONS = frozenset(
    {
        ".bntx",
        ".bfres",
        ".xci",
        ".nsp",
        ".nca",
    }
)

# Media / texture / 3D model extensions blocked outside explicit original-doc allowlist.
MEDIA_AND_MODEL_EXTENSIONS = frozenset(
    {
        ".png",
        ".jpg",
        ".jpeg",
        ".webp",
        ".gif",
        ".bmp",
        ".ico",
        ".tif",
        ".tiff",
        ".tga",
        ".dds",
        ".ktx",
        ".ktx2",
        ".glb",
        ".gltf",
        ".fbx",
        ".obj",
        ".dae",
        ".stl",
    }
)

# Reserved prefix and narrow image set for original project-authored documentation diagrams only.
ORIGINAL_DOC_IMAGE_PREFIX = "docs/assets/original/"
ORIGINAL_DOC_IMAGE_EXTENSIONS = frozenset({".png", ".jpg", ".jpeg", ".webp", ".gif"})

DIRECT_ASSET_URL_RE = re.compile(
    r"https?://[^\s<>'\"`)\]]+\.(?:"
    r"webp|png|jpe?g|gif|bmp|tga|dds|ktx2?|glb|gltf|fbx|obj|bntx|bfres"
    r")(?=[?#\s<>'\"`)\],;，。；）]|$)",
    re.IGNORECASE,
)


def list_tracked_files(repo_root: pathlib.Path) -> list[str]:
    result = subprocess.run(
        ["git", "ls-files", "-z"],
        cwd=repo_root,
        check=True,
        capture_output=True,
    )
    entries = [p for p in result.stdout.decode("utf-8").split("\0") if p]
    return sorted(entries)


def check_files(repo_root: pathlib.Path, rel_paths: Iterable[str]) -> list[str]:
    errors: list[str] = []
    normalized = sorted(p.replace("\\", "/") for p in rel_paths)
    path_set = set(normalized)

    # 1. Verify root LICENSE exists and contains standard GNU GPL v3 header.
    if "LICENSE" not in path_set:
        errors.append("Missing tracked root LICENSE file.")
    else:
        lic_path = repo_root / "LICENSE"
        try:
            lic_text = lic_path.read_text(encoding="utf-8")
        except (OSError, UnicodeDecodeError) as exc:
            errors.append(f"LICENSE is not readable UTF-8: {exc}")
        else:
            if (
                "GNU GENERAL PUBLIC LICENSE" not in lic_text
                or "Version 3, 29 June 2007" not in lic_text
            ):
                errors.append(
                    "LICENSE must contain standard GNU General Public License v3.0 text."
                )

    for rel in normalized:
        clean_rel = posixpath.normpath(rel)
        full_path = repo_root / clean_rel
        suffix = pathlib.PurePosixPath(clean_rel).suffix.lower()

        # 2. Block prohibited media, textures, 3D models, and game dumps.
        if suffix in HARD_BLOCKED_EXTENSIONS:
            errors.append(f"Prohibited game/package binary tracked: {rel}")
            continue

        if suffix in MEDIA_AND_MODEL_EXTENSIONS:
            is_allowed_original_doc_image = (
                clean_rel.startswith(ORIGINAL_DOC_IMAGE_PREFIX)
                and suffix in ORIGINAL_DOC_IMAGE_EXTENSIONS
            )
            if not is_allowed_original_doc_image:
                errors.append(
                    f"Prohibited media/model asset tracked outside "
                    f"'{ORIGINAL_DOC_IMAGE_PREFIX}': {rel}"
                )
            continue

        # 3 & 4. Check UTF-8 without BOM and direct asset URLs in text files.
        try:
            raw = full_path.read_bytes()
        except OSError as exc:
            errors.append(f"Cannot read tracked file {rel}: {exc}")
            continue

        if raw.startswith(b"\xef\xbb\xbf"):
            errors.append(f"UTF-8 BOM is not allowed: {rel}")

        try:
            text = raw.decode("utf-8")
        except UnicodeDecodeError:
            errors.append(f"Unexpected non-UTF-8 binary file tracked: {rel}")
            continue

        for lineno, line in enumerate(text.splitlines(), start=1):
            for match in DIRECT_ASSET_URL_RE.finditer(line):
                errors.append(
                    f"Prohibited direct media/model URL in {rel}:{lineno}: "
                    f"{match.group(0)}"
                )

    return errors


def main(argv: list[str] | None = None) -> int:
    repo_root = (
        pathlib.Path(argv[1]).resolve()
        if argv and len(argv) > 1
        else pathlib.Path(__file__).resolve().parent.parent
    )
    tracked = list_tracked_files(repo_root)
    errors = check_files(repo_root, tracked)
    if errors:
        for err in errors:
            print(f"[hygiene] FAIL: {err}", file=sys.stderr)
        return 1
    print(f"[hygiene] OK: {len(tracked)} tracked files checked.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
