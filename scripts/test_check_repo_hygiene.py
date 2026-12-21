#!/usr/bin/env python3
"""Unit & property tests for scripts/check_repo_hygiene.py."""

from __future__ import annotations

import pathlib
import tempfile
import unittest

import check_repo_hygiene as hygiene

VALID_GPL3_STUB = (
    "                    GNU GENERAL PUBLIC LICENSE\n"
    "                       Version 3, 29 June 2007\n"
)


class RepoHygieneTests(unittest.TestCase):
    def _make_valid_repo(self, root: pathlib.Path) -> list[str]:
        (root / "LICENSE").write_text(VALID_GPL3_STUB, encoding="utf-8")
        (root / "README.md").write_text(
            "# PokoLoom\n\nSee https://github.com/XiaoyuBook/pokoloom\n",
            encoding="utf-8",
        )
        return ["LICENSE", "README.md"]

    def test_valid_minimal_repo_passes(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            tracked = self._make_valid_repo(root)
            self.assertEqual(hygiene.check_files(root, tracked), [])

    def test_missing_or_wrong_license_fails(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            (root / "README.md").write_text("# PokoLoom\n", encoding="utf-8")
            errors = hygiene.check_files(root, ["README.md"])
            self.assertTrue(any("Missing tracked root LICENSE" in e for e in errors))

            (root / "LICENSE").write_text("MIT License\n", encoding="utf-8")
            errors = hygiene.check_files(root, ["LICENSE", "README.md"])
            self.assertTrue(any("Version 3" in e or "GPL" in e or "GNU General Public License" in e for e in errors))

    def test_all_blocked_extensions_rejected_case_insensitively(self) -> None:
        all_blocked = sorted(
            hygiene.HARD_BLOCKED_EXTENSIONS | hygiene.MEDIA_AND_MODEL_EXTENSIONS
        )
        for ext in all_blocked:
            for variant in (ext.lower(), ext.upper()):
                with self.subTest(ext=variant):
                    with tempfile.TemporaryDirectory() as tmp:
                        root = pathlib.Path(tmp)
                        tracked = self._make_valid_repo(root)
                        rel = f"data/sample{variant}"
                        target = root / rel
                        target.parent.mkdir(parents=True, exist_ok=True)
                        target.write_bytes(b"\x00\x01\x02")
                        errors = hygiene.check_files(root, [*tracked, rel])
                        self.assertTrue(
                            any(rel in e for e in errors),
                            f"Expected {rel} to be rejected, got: {errors}",
                        )

    def test_original_doc_prefix_allows_image_but_still_blocks_game_binaries(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            tracked = self._make_valid_repo(root)

            allowed_img = "docs/assets/original/diagram.png"
            (root / allowed_img).parent.mkdir(parents=True, exist_ok=True)
            (root / allowed_img).write_bytes(b"\x89PNG\r\n\x1a\n")
            self.assertEqual(hygiene.check_files(root, [*tracked, allowed_img]), [])

            blocked_dump = "docs/assets/original/model.bfres"
            (root / blocked_dump).write_bytes(b"FRES")
            errors = hygiene.check_files(root, [*tracked, blocked_dump])
            self.assertTrue(any(blocked_dump in e for e in errors))

            blocked_model = "docs/assets/original/chair.glb"
            (root / blocked_model).write_bytes(b"glTF")
            errors = hygiene.check_files(root, [*tracked, blocked_model])
            self.assertTrue(any(blocked_model in e for e in errors))

            traversal_img = "docs/assets/original/../leak.png"
            (root / "docs/assets/leak.png").write_bytes(b"\x89PNG\r\n\x1a\n")
            errors = hygiene.check_files(root, [*tracked, traversal_img])
            self.assertTrue(any(traversal_img in e for e in errors))

    def test_direct_asset_urls_rejected_and_normal_urls_allowed(self) -> None:
        proto = "https://"
        bad_urls = [
            f"{proto}example.com/sprites/item.webp",
            f"{proto}cdn.example.org/assets/ICON.PNG?v=2",
            f"{proto}files.example.net/models/house.glb#mesh",
        ]
        for url in bad_urls:
            with self.subTest(url=url):
                with tempfile.TemporaryDirectory() as tmp:
                    root = pathlib.Path(tmp)
                    tracked = self._make_valid_repo(root)
                    doc = root / "docs" / "note.md"
                    doc.parent.mkdir(parents=True, exist_ok=True)
                    doc.write_text(f"Link: {url}\n", encoding="utf-8")
                    errors = hygiene.check_files(root, [*tracked, "docs/note.md"])
                    self.assertTrue(
                        any("Prohibited direct media/model URL" in e for e in errors),
                        f"Expected {url} to be rejected, got: {errors}",
                    )

        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            tracked = self._make_valid_repo(root)
            doc = root / "docs" / "refs.md"
            doc.parent.mkdir(parents=True, exist_ok=True)
            doc.write_text(
                f"Upstream: {proto}github.com/Xzonn/PokemonPokopiaDatabase\n"
                f"License: {proto}www.gnu.org/licenses/gpl-3.0.html\n",
                encoding="utf-8",
            )
            self.assertEqual(hygiene.check_files(root, [*tracked, "docs/refs.md"]), [])

    def test_utf8_bom_rejected(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            tracked = self._make_valid_repo(root)
            bad = root / "notes.md"
            bad.write_bytes(b"\xef\xbb\xbfhello\n")
            errors = hygiene.check_files(root, [*tracked, "notes.md"])
            self.assertTrue(any("UTF-8 BOM" in e for e in errors))


if __name__ == "__main__":
    unittest.main()
