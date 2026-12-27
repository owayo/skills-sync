"""Exercise the release and cask checks without GitHub credentials or Homebrew."""

import hashlib
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

from update import published_version, update_cask, verify_archive


def cask(version, digest):
    return f'''cask "skills-sync" do
  version "{version}"
  sha256 "{digest}"

  url "https://github.com/owayo/skills-sync/releases/download/v#{{version}}/skills-sync-#{{version}}-aarch64-apple-darwin.tar.gz"
  depends_on arch: :arm64

  app "Skills Sync.app"
end
'''


class HomebrewTests(unittest.TestCase):
    def test_manual_and_automatic_updates_require_latest_stable_release(self):
        release = {"tagName": "v26.12.110", "isDraft": False, "isPrerelease": False}
        for tag in ("", "v26.12.110"):
            self.assertEqual(published_version(release, tag), "26.12.110")
        with self.assertRaises(ValueError):
            published_version(release, "v26.12.109")
        for change in (
            {"isDraft": True},
            {"isPrerelease": True},
            {"tagName": "v26.12.110-rc1"},
            {"tagName": "v26.13.110"},
        ):
            with self.subTest(change=change), self.assertRaises(ValueError):
                published_version(release | change, "")

    def test_archive_needs_one_exact_checksum(self):
        with TemporaryDirectory() as tmp:
            archive = Path(tmp) / "skills-sync-26.12.110-aarch64-apple-darwin.tar.gz"
            archive.write_bytes(b"test archive")
            digest = hashlib.sha256(archive.read_bytes()).hexdigest()
            entry = f"{digest}  {archive.name}\n"
            other = f"{digest}  skills-sync-26.12.110-macos-arm64.pkg\n"
            self.assertEqual(verify_archive(archive, other + entry), digest)
            for invalid in ("", other, entry * 2, entry.replace(digest, "0" * 64)):
                with self.subTest(sums=invalid), self.assertRaises(ValueError):
                    verify_archive(archive, invalid)
            archive.write_bytes(b"")
            with self.assertRaises(ValueError):
                verify_archive(
                    archive, f"{hashlib.sha256().hexdigest()}  {archive.name}"
                )

    def test_update_changes_only_version_and_hash_once(self):
        old = cask("26.9.109", "a" * 64)
        new = cask("26.10.100", "b" * 64)
        for before in (old, new):
            self.assertEqual(update_cask(before, "26.10.100", "b" * 64), new)

    def test_reject_downgrade_replaced_archive_and_unexpected_cask(self):
        current = cask("26.12.110", "a" * 64)
        for version in ("26.9.109", "26.12.110"):
            with self.subTest(version=version), self.assertRaises(ValueError):
                update_cask(current, version, "c" * 64)
        for bad in (
            current + current,
            current.replace("sha256", "sha1"),
            current.replace("aarch64-apple-darwin.tar.gz", "macos-arm64.pkg"),
        ):
            with self.subTest(cask=bad), self.assertRaises(ValueError):
                update_cask(bad, "27.1.100", "c" * 64)


if __name__ == "__main__":
    unittest.main()
